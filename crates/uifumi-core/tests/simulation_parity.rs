use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use uifumi_core::{
    simulate::{
        simulate_document, simulate_document_batch, simulate_single_regex, SimulateCaseOverride,
        SimulateRequest,
    },
    test_runner::{run_document_tests, TestScenario, TestTurn},
    workspace::{
        load_workspace, unpack_bytes_to_dir, LuaTriggerItem, RegexItem, WorkspaceDocument,
    },
};

fn trigger(code: &str) -> LuaTriggerItem {
    LuaTriggerItem {
        id: "t1".into(),
        trigger_id: "t1".into(),
        name: "probe".into(),
        event: "display".into(),
        content: code.into(),
        ..Default::default()
    }
}

#[test]
fn cbs_card_fields_expand_from_residual_in_text_lua_and_regex() {
    let stage = tempfile::tempdir().unwrap();
    let input = "{{scenario}}|{{personality}}|{{charpersona}}";
    let card = json!({
        "spec":"chara_card_v3", "spec_version":"3.0",
        "data": {
            "name":"Same", "first_mes":input, "description":"",
            "personality":"calm {{char}} {{getvar::health}}", "scenario":"station {{user}}"
        }
    });
    unpack_bytes_to_dir(
        "json",
        "card",
        &serde_json::to_vec(&card).unwrap(),
        stage.path(),
    )
    .unwrap();
    let mut doc = load_workspace(stage.path()).unwrap();
    doc.lua_triggers = vec![trigger(
        "setChatVar('id', 'copy', cbs('{{scenario}}|{{personality}}|{{charpersona}}'))",
    )];
    let req = SimulateRequest {
        user_name: "Agent".into(),
        variables: BTreeMap::from([("health".into(), "13".into())]),
        ..Default::default()
    };
    let res = simulate_document(&doc, &req);
    let expected = "station Agent|calm Same 13|calm Same 13";
    assert_eq!(res.lua_error, None);
    assert_eq!(res.after_cbs, expected);
    assert_eq!(res.resolved_variables["copy"], expected);
    let rule = RegexItem {
        in_pattern: "replacement".into(),
        out_pattern: input.into(),
        ..Default::default()
    };
    let preview = simulate_single_regex(
        &doc,
        &rule,
        "replacement",
        &req.user_name,
        &req.variables,
        &req.toggles,
    )
    .unwrap();
    assert_eq!(preview, expected);
    doc.scenario = "{{personality}}".into();
    doc.personality = "loop{{scenario}}".into();
    assert_eq!(simulate_document(&doc, &req).after_cbs, "loop|loop|loop");
}

#[test]
fn seeded_lua_matches_uimori_rng_and_utc_clock_in_independent_cases() {
    let doc = WorkspaceDocument {
        first_message: "{{unixtime}}".into(),
        lua_triggers: vec![trigger(
            r#"
            assert(os.execute == nil and os.getenv == nil and os.remove == nil)
            setChatVar('id', 'a', math.random(1, 1000000))
            setChatVar('id', 'b', math.random(1, 1000000))
            setChatVar('id', 'c', math.random(1, 1000000))
            assert(tostring(os.time()) == cbs('{{unixtime}}'))
            local leap = os.time({year=2024, month=2, day=29, hour=13})
            assert(os.date('%c %j %w', leap) == '2024-02-29 13:00:00 060 4')
            assert(os.date('!*t', -1).year == 1969)
            math.randomseed()
            setChatVar('id', 'replay_a', math.random(1, 1000000))
            for _, args in ipairs({{0}, {1.5}, {4, 3}, {0, 2^48 + 1}, {math.mininteger, math.maxinteger}}) do
              local ok, err = pcall(math.random, table.unpack(args))
              assert(not ok and err == 'RISU_NATIVE_RANDOM_ARGUMENT')
            end
            math.randomseed(os.time())
            setChatVar('id', 'reset', math.random(1, 1000000))
            "#,
        )],
        ..Default::default()
    };
    let cases = [0, 37, 39, 123456789, 37].map(|seed| SimulateCaseOverride {
        seed: Some(seed),
        ..Default::default()
    });
    let results = simulate_document_batch(&doc, &SimulateRequest::default(), &cases);
    // Uimori v0.63 (commit 097a2e4c / PR #415): Lua 5.4 unbiased PRNG with matching randomSeed and now=946684800000.
    let expected = [
        ["275394", "909833", "391084"],
        ["39800", "714904", "688402"],
        ["248945", "350282", "709845"],
        ["21868", "487138", "317189"],
        ["39800", "714904", "688402"],
    ];
    assert_eq!(results.len(), expected.len());
    for ((_, res), draws) in results.iter().zip(expected) {
        assert_eq!(res.lua_error, None);
        assert_eq!(res.after_cbs, "946684800");
        assert_eq!(res.resolved_variables["reset"], "734944");
        assert_eq!(res.resolved_variables["replay_a"], draws[0]);
        assert_eq!(
            ["a", "b", "c"].map(|k| res.resolved_variables[k].as_str()),
            draws
        );
    }
}

#[test]
fn unseeded_simulation_reads_one_current_time_in_both_languages() {
    let doc = WorkspaceDocument {
        first_message: "{{unixtime}}".into(),
        lua_triggers: vec![trigger("setChatVar('id', 'now', os.time())")],
        ..Default::default()
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let start = now();
    let result = simulate_document(&doc, &SimulateRequest::default());
    let end = now();
    assert_eq!(result.lua_error, None);
    assert_eq!(result.resolved_variables["now"], result.after_cbs);
    assert!((start..=end).contains(&result.after_cbs.parse::<u64>().unwrap()));
}

#[test]
fn seeded_scenarios_advance_across_turns_and_restart_on_replay() {
    let doc = WorkspaceDocument {
        lua_triggers: vec![trigger("setChatVar('id', 'n', math.random(1, 1000000))")],
        ..Default::default()
    };
    let scenario = TestScenario {
        seed: Some(37),
        turns: vec![TestTurn::default(); 3],
        ..Default::default()
    };
    let cases = [scenario.clone(), scenario];
    let report = run_document_tests(&doc, Path::new("."), None, Some(&cases)).unwrap();
    assert_eq!(report.passed_scenarios, 2);
    for sc in report.scenarios {
        let draws: Vec<_> = sc
            .turns
            .iter()
            .map(|turn| &turn.resolved_variables["n"])
            .collect();
        assert_eq!(draws, ["39800", "109", "86654"]);
    }
}

#[test]
fn lua_llm_awaitable_on_form_submit_stop_chat_edittrans_and_cbs_asset_tags_match_uimori_v063() {
    // 1. LLM / axLLM / simpleLLM work both directly and via :await(), respect llm_mock, and block on display
    let llm_doc = WorkspaceDocument {
        first_message: "ok".into(),
        lua_triggers: vec![LuaTriggerItem {
            id: "t_llm".into(),
            trigger_id: "t_llm".into(),
            name: "llm_probe".into(),
            event: "start".into(),
            content: r#"
                function onFormSubmit(id, data)
                  local a = LLM(id, { { role = "user", content = data } })
                  local b = axLLM(id, "aux"):await()
                  local c = simpleLLM(id, "simple"):await()
                  setChatVar(id, "received", tostring(data))
                  setChatVar(id, "direct_ok", tostring(a.success) .. ":" .. a.result)
                  setChatVar(id, "awaited_ok", tostring(b.success) .. ":" .. b.result .. "|" .. c.result)
                  return false
                end
            "#
            .into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let form_res = simulate_document(
        &llm_doc,
        &SimulateRequest {
            message: "action=cast&slot=2".into(),
            lua_event: Some("form".into()),
            llm_mock: Some("mock-reply".into()),
            ..Default::default()
        },
    );
    assert_eq!(form_res.lua_error, None);
    assert_eq!(form_res.resolved_variables["received"], "action=cast&slot=2");
    assert_eq!(form_res.resolved_variables["direct_ok"], "true:mock-reply");
    assert_eq!(
        form_res.resolved_variables["awaited_ok"],
        "true:mock-reply|mock-reply"
    );
    assert!(form_res.lua_logs.iter().any(|l| l.starts_with("[LLM]")));
    assert!(form_res.lua_logs.iter().any(|l| l.starts_with("[axLLM]")));
    assert!(form_res.lua_logs.iter().any(|l| l.starts_with("[simpleLLM]")));
    assert!(form_res.lua_logs.iter().any(|l| l == "[effect] stopChat"));

    // Display event must block LLM just like Uimori's RISU_NATIVE_INTERACTION_BLOCKED
    let display_llm_doc = WorkspaceDocument {
        first_message: "hi".into(),
        lua_triggers: vec![trigger("LLM('id', 'nope')")],
        ..Default::default()
    };
    let blocked = simulate_document(&display_llm_doc, &SimulateRequest::default());
    assert!(blocked
        .lua_error
        .as_deref()
        .is_some_and(|e| e.contains("display 이벤트에서는")));

    // 2. edittrans regex mode and Uimori asset CBS tags ({{bg}}, {{path}}, {{source}}, {{video-img}})
    let asset_doc = WorkspaceDocument {
        first_message: "{{bg::{{getvar::scene}}}}|{{path::{{getvar::scene}}}}|{{source::{{getvar::scene}}}}|{{video-img::{{getvar::clip}}}}|RAW_TAG".into(),
        regex_scripts: vec![RegexItem {
            id: "rx_trans".into(),
            comment: "Translate post-process".into(),
            regex_type: "edittrans".into(),
            flag: "g".into(),
            able_flag: true,
            in_pattern: "RAW_TAG".into(),
            out_pattern: "TRANSLATED".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let trans_res = simulate_document(
        &asset_doc,
        &SimulateRequest {
            mode: "edittrans".into(),
            variables: BTreeMap::from([
                ("scene".into(), "night_castle".into()),
                ("clip".into(), "intro_loop".into()),
            ]),
            ..Default::default()
        },
    );
    assert_eq!(trans_res.lua_error, None);
    assert_eq!(
        trans_res.after_regex,
        "{{bg::night_castle}}|{{path::night_castle}}|{{source::night_castle}}|{{video-img::intro_loop}}|TRANSLATED"
    );
    assert_eq!(trans_res.applied_regex, vec!["Translate post-process"]);
}
