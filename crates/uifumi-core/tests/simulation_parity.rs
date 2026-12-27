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
fn ordered_turn_stages_preserve_traces_prompt_isolation_and_replay_state() {
    use uifumi_core::workspace::{ArtifactKind, LorebookItem};

    let doc = WorkspaceDocument {
        kind: ArtifactKind::Charx,
        variables: "hp=5\nmode=base\n".into(),
        first_message: "{{getvar::hp}}/{{tempvar::mark}}/{{getvar::mode}} MARK".into(),
        description: "{{setvar::hp::77}}D={{tempvar::badge}} {{unknown_desc}}".into(),
        personality: "P={{getvar::hp}}/{{roll::1d10000}}".into(),
        trigger_scripts: vec![
            json!({"comment":"skip","type":"start"}),
            json!({"comment":"gain","type":"display","effect":[
                {"type":"setvar","var":"hp","operator":"+=","value":1}
            ]}),
        ],
        lua_triggers: vec![trigger(r#"
            print("gain=" .. getChatVar("id", "hp"))
            setChatVar("id", "hp", 2 * tonumber(getChatVar("id", "hp")))
            listenEdit("editDisplay", function(id, text)
                return text .. ":{{roll::1d10000}}"
            end)
        "#)],
        lorebook: vec![
            LorebookItem {
                id: "bell".into(),
                comment: "Bell".into(),
                keys: "bell".into(),
                insert_order: 10,
                content: "@@keep_activate_after_match\n{{settempvar::mark::echo}}{{addvar::hp::3}}amber {{getvar::hp}}".into(),
                ..Default::default()
            },
            LorebookItem {
                id: "amber".into(),
                comment: "Amber".into(),
                keys: "amber".into(),
                insert_order: 5,
                content: "@@dont_activate_after_match\n@@depth 1\n@@role user\n{{addvar::hp::4}}one {{tempvar::mark}}".into(),
                ..Default::default()
            },
        ],
        regex_scripts: vec![
            RegexItem {
                regex_type: "editoutput".into(),
                comment: "badge".into(),
                in_pattern: r"R(\d+)".into(),
                out_pattern: "[$1]{{setvar::mode}}{{settempvar::badge::on}}{{unknown_output}}".into(),
                ..Default::default()
            },
            RegexItem {
                regex_type: "editoutput".into(),
                comment: "bonus".into(),
                flag: "g<order 10>".into(),
                able_flag: true,
                in_pattern: "MARK".into(),
                out_pattern: "{{addvar::hp::10}}R{{getvar::hp}}".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let req = SimulateRequest {
        mode: "editoutput".into(),
        lua_event: Some("display".into()),
        message: "bell".into(),
        variables: BTreeMap::from([("hp".into(), "7".into()), ("mode".into(), "hard".into())]),
        scan_depth: Some(1),
        enable_recursion: true,
        seed: Some(37),
        ..Default::default()
    };
    let res = simulate_document(&doc, &req);
    // Characterization of the full observable turn on 63ac1be, including the
    // compile-only write to hp and a draw consumed while rendering personality.
    assert_eq!(
        serde_json::to_value(&res).unwrap(),
        json!({
            "active_lore": [
                {"comment":"Bell", "file_path":"", "insert_order":10, "reason":"key:bell", "estimated_tokens":3},
                {"comment":"Amber", "file_path":"", "insert_order":5, "reason":"recursion(1):key:amber", "estimated_tokens":3}
            ],
            "compiled_messages": [
                {"role":"system", "source":"lorebook:before_char", "content":"amber 19", "estimated_tokens":3},
                {"role":"system", "source":"description", "content":"D=on {{unknown_desc}}", "estimated_tokens":7},
                {"role":"system", "source":"personality", "content":"P=77/6740", "estimated_tokens":3},
                {"role":"user", "source":"lorebook:at_depth", "content":"one echo", "estimated_tokens":3},
                {"role":"user", "source":"user_message", "content":"bell", "estimated_tokens":2}
            ],
            "unexpanded_cbs": ["{{unknown_output}}", "{{unknown_desc}}"],
            "before_text": doc.first_message,
            "after_lua": "{{getvar::hp}}/{{tempvar::mark}}/{{getvar::mode}} MARK:{{roll::1d10000}}",
            "after_cbs": "23/echo/hard MARK:2664",
            "after_regex": "23/echo/hard [33]{{unknown_output}}:2664",
            "applied_regex": ["bonus","badge"],
            "lua_logs": ["gain=8"],
            "trigger_traces": [
                {"name":"skip", "event":"start", "executed":false, "reason":"skipped:event=start"},
                {"name":"gain", "event":"display", "executed":true, "reason":"structured-effect"},
                {"name":"probe", "event":"display", "executed":true, "reason":"event:display"}
            ],
            "resolved_variables": {
                "__internal_da_amber":"true", "__internal_ka_bell":"true", "hp":"33", "mode":"base"
            },
            "estimated_tokens":19
        })
    );

    let scenario = TestScenario {
        mode: Some(req.mode),
        variables: req.variables,
        scan_depth: req.scan_depth,
        enable_recursion: Some(req.enable_recursion),
        seed: req.seed,
        turns: vec![
            TestTurn {
                user: req.message,
                lua_event: req.lua_event,
                ..Default::default()
            },
            TestTurn {
                user: "again".into(),
                mode: Some("editdisplay".into()),
                input_text: Some("{{getvar::hp}}/{{tempvar::badge}}/{{getvar::mode}}".into()),
                ..Default::default()
            },
            TestTurn {
                user: "last".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let report = run_document_tests(&doc, Path::new("."), None, Some(&[scenario])).unwrap();
    let turns = &report.scenarios[0].turns;
    assert_eq!(turns[0].after_regex, res.after_regex);
    assert_eq!(turns[0].resolved_variables, res.resolved_variables);
    // Only overrides persist. The badge is temporary and Amber was one-shot.
    assert_eq!(turns[1].after_regex, "71//base:3946");
    assert_eq!(turns[1].active_lore, ["Bell"]);
    assert_eq!(turns[1].resolved_variables["hp"], "71");
    assert_eq!(turns[1].estimated_tokens, 8);
    // The previous assistant output is now part of the compiled history.
    assert_eq!(
        turns[1].unexpanded_cbs,
        ["{{unknown_desc}}", "{{unknown_output}}"]
    );
    // Back in editoutput, callback registration still doubles hp. The
    // display-only gain and editDisplay callback no longer run.
    assert_eq!(
        turns[2].after_regex,
        "145/echo/base [155]{{unknown_output}}"
    );
    assert_eq!(turns[2].resolved_variables["hp"], "155");
}

#[test]
fn preset_preview_and_prompt_compile_share_only_unchanged_first_pass_blocks() {
    use uifumi_core::workspace::{ArtifactKind, LorebookItem, PromptBlockItem};

    let mut doc = WorkspaceDocument {
        kind: ArtifactKind::Risup,
        variables: "n=0\n".into(),
        description: "{{addvar::n::10}}description".into(),
        lorebook: vec![LorebookItem {
            always_active: true,
            content: "@@position pt_stage\ninterlude".into(),
            ..Default::default()
        }],
        prompts: vec![
            PromptBlockItem {
                id: "skip".into(),
                block_type: "cache".into(),
                text: "{{addvar::n::100}}".into(),
                ..Default::default()
            },
            PromptBlockItem {
                id: "stage".into(),
                name: Some("Stage".into()),
                block_type: "chatML".into(),
                text: "<|im_start|>assistant\n{{addvar::n::1}}N={{getvar::n}}/{{roll::1d10000}}<|im_end|>".into(),
                ..Default::default()
            },
            PromptBlockItem {
                id: "note".into(),
                block_type: "authornote".into(),
                inner_format: Some("[{{slot}}] {{getvar::n}}".into()),
                default_text: Some("default".into()),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let req = SimulateRequest {
        seed: Some(37),
        ..Default::default()
    };
    let res = simulate_document(&doc, &req);
    assert_eq!(res.resolved_variables["n"], "1");
    assert_eq!(
        res.after_cbs,
        "<|im_start|>assistant\nN=1/2664<|im_end|>\n\n[] 1"
    );
    assert!(!res.prompt_blocks[0].active);
    assert_eq!(res.prompt_blocks[2].rendered_text, "[] 1");
    let messages = |res: &uifumi_core::simulate::SimulateResult| {
        res.compiled_messages
            .iter()
            .map(|m| format!("{} {} {}", m.role, m.source, m.content))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        messages(&res),
        [
            "assistant Stage N=1/2664",
            "system lorebook:pt_stage interlude",
            "system note [default] 11",
        ]
    );
    let explicit = simulate_document(
        &doc,
        &SimulateRequest {
            input_text: Some("{{setvar::n::20}}override".into()),
            ..req.clone()
        },
    );
    assert!(explicit.prompt_blocks.is_empty());
    assert_eq!(explicit.after_cbs, "override");
    assert_eq!(explicit.resolved_variables["n"], "20");
    assert_eq!(
        messages(&explicit),
        [
            "assistant Stage N=31/2664",
            "system lorebook:pt_stage interlude",
            "system note [default] 31",
        ]
    );
    doc.lua_triggers = vec![trigger(
        "listenEdit('editDisplay', function() return '{{setvar::n::20}}override' end)",
    )];
    let rewritten = simulate_document(&doc, &req);
    assert_eq!(rewritten.lua_error, None);
    assert!(rewritten.prompt_blocks.is_empty());
    assert_eq!(rewritten.after_cbs, explicit.after_cbs);
    assert_eq!(rewritten.compiled_messages, explicit.compiled_messages);
}

#[test]
fn unplaced_template_lore_replays_in_activation_order() {
    use uifumi_core::workspace::{ArtifactKind, LorebookItem, PromptBlockItem};
    let mut doc = WorkspaceDocument {
        kind: ArtifactKind::Charx,
        lorebook: ["z", "x", "y", "Z"]
            .map(|key| LorebookItem {
                always_active: true,
                content: format!("@@position pt_{key}\n{key}"),
                ..Default::default()
            })
            .to_vec(),
        ..Default::default()
    };
    let req = SimulateRequest {
        seed: Some(37),
        ..Default::default()
    };
    // Unmatched slots are kept as a fallback by Uifumi. Group the same key
    // case-insensitively, without randomizing the order of distinct groups.
    let expected = "z\n\nZ\n\nx\n\ny";
    assert_eq!(
        simulate_document(&doc, &req).compiled_messages[0].content,
        expected
    );
    doc.kind = ArtifactKind::Risup;
    doc.manifest.formatting_order = vec![json!("lorebook")];
    assert_eq!(
        simulate_document(&doc, &req).compiled_messages[0].content,
        expected
    );
    doc.prompts = vec![PromptBlockItem {
        block_type: "plain".into(),
        name: Some("X".into()),
        type2: Some("x".into()),
        ..Default::default()
    }];
    let res = simulate_document(&doc, &req);
    let slots = res
        .compiled_messages
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>();
    assert_eq!(slots, ["x", "z", "Z", "y"]);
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

#[test]
fn lua_v2026_12_parity_greetings_alert_input_chat_ids_and_chatml_thoughts() {
    use uifumi_core::{
        simulate::SimChatMessage,
        workspace::{ArtifactKind, GreetingItem, LorebookItem, PromptBlockItem, WorkspaceManifest},
    };

    // 1. getCharacterFirstMessage(id, index?), getCharacterLastMessage(id) fallback to selected
    //    alternate greeting, @@is_greeting parity, alertInput defaultValue, and chatId aliasing.
    let doc = WorkspaceDocument {
        kind: ArtifactKind::Charx,
        manifest: WorkspaceManifest {
            name: "RisuV2026Bot".into(),
            ..Default::default()
        },
        first_message: "Primary Greeting".into(),
        greetings: vec![
            GreetingItem {
                id: "g1".into(),
                file_path: "greetings/01.md".into(),
                title: "Alt 0".into(),
                content: "Alt Greeting Zero".into(),
            },
            GreetingItem {
                id: "g2".into(),
                file_path: "greetings/02.md".into(),
                title: "Alt 1".into(),
                content: "Alt Greeting One".into(),
            },
        ],
        lorebook: vec![LorebookItem {
            id: "l_greet".into(),
            file_path: "lorebook/alt1.md".into(),
            comment: "Alt1Lore".into(),
            always_active: true,
            content: "@@is_greeting 2\nALT1_ACTIVE".into(),
            ..Default::default()
        }],
        lua_triggers: vec![LuaTriggerItem {
            id: "lua_v2026".into(),
            file_path: "scripts/lua/v2026.lua".into(),
            name: "v2026".into(),
            event: "output".into(),
            low_level_access: true,
            content: r#"
function onOutput(id)
    local fm_def = getCharacterFirstMessage(id)
    local fm_m1 = getCharacterFirstMessage(id, -1)
    local fm_0 = getCharacterFirstMessage(id, 0)
    local fm_1 = getCharacterFirstMessage(id, 1)
    local fm_floor = getCharacterFirstMessage(id, 1.9)
    local fm_oob = getCharacterFirstMessage(id, 5)
    local fm_neg = getCharacterFirstMessage(id, -2)
    local fm_bad = getCharacterFirstMessage(id, "nope")
    setChatVar(id, "fm_summary", table.concat({
        fm_def, fm_m1, fm_0, fm_1, fm_floor,
        fm_oob == "" and "EMPTY" or fm_oob,
        fm_neg == "" and "EMPTY" or fm_neg,
        fm_bad == "" and "EMPTY" or fm_bad
    }, "|"))

    -- History has only user messages, so getCharacterLastMessage falls back to active greeting (Alt 1)
    setChatVar(id, "last_before", getCharacterLastMessage(id))

    -- alertInput with string default, number default, and omitted default
    local inp_str = alertInput(id, "Hero Name?", "Aria"):await()
    local inp_num = alertInput(id, "Age?", 21):await()
    local inp_empty = alertInput(id, "Optional?"):await()
    setChatVar(id, "inputs", inp_str .. "|" .. inp_num .. "|" .. (inp_empty == "" and "EMPTY" or inp_empty))

    -- getChat / getFullChat / getRecentChats expose Risu-compatible chatId alias alongside id/time
    local full = getFullChat(id)
    local first_msg = getChat(id, 0)
    local recent = getRecentChats(id, 2)
    setChatVar(id, "chat_meta", table.concat({
        tostring(first_msg.id),
        tostring(first_msg.chatId),
        tostring(first_msg.time),
        tostring(full[1].chatId),
        tostring(recent[1].chatId),
        tostring(recent[2].id == recent[2].chatId and recent[2].chatId ~= nil)
    }, "|"))

    -- setFullChat: match via chatId (ignoring forged time), reject duplicate chatId aliasing, and accept new msg
    setFullChat(id, {
        { role = "user", data = "first-edited", chatId = "msg-u1", time = 999999 },
        { role = "char", data = "dup-alias", chatId = "msg-u1", time = 888888 },
        { role = "char", data = "brand-new" }
    })
    local after = getFullChat(id)
    setChatVar(id, "after_set", table.concat({
        tostring(after[1].id),
        tostring(after[1].chatId),
        tostring(after[1].time),
        tostring(after[2].id),
        tostring(after[2].chatId),
        tostring(after[2].time),
        tostring(after[3].id),
        tostring(after[3].chatId),
        getCharacterLastMessage(id)
    }, "|"))

    -- Emptying chat restores fallback to active greeting
    cutChat(id, 0, 0)
    setChatVar(id, "last_after_cut", getCharacterLastMessage(id))
end
"#
            .into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let res = simulate_document(
        &doc,
        &SimulateRequest {
            mode: "editoutput".into(),
            message: "hello".into(),
            greeting_index: Some(1),
            chat_history: vec![SimChatMessage {
                role: "user".into(),
                content: "user-only-turn".into(),
                id: Some("msg-u1".into()),
                time: Some(1_700_000_000_000),
            }],
            ..Default::default()
        },
    );
    assert_eq!(res.lua_error, None, "lua_error={:?}", res.lua_error);
    assert!(
        res.active_lore.iter().any(|l| l.comment == "Alt1Lore"),
        "expected @@is_greeting 2 lore active: {:?}",
        res.active_lore
    );
    assert_eq!(
        res.resolved_variables.get("fm_summary").map(String::as_str),
        Some("Primary Greeting|Primary Greeting|Alt Greeting Zero|Alt Greeting One|Alt Greeting One|EMPTY|EMPTY|EMPTY")
    );
    assert_eq!(
        res.resolved_variables.get("last_before").map(String::as_str),
        Some("Alt Greeting One")
    );
    assert_eq!(
        res.resolved_variables.get("inputs").map(String::as_str),
        Some("Aria|21|EMPTY")
    );
    assert!(
        res.lua_logs
            .iter()
            .any(|l| l.contains("[alertInput] Hero Name? (default=Aria)")),
        "expected alertInput default log: {:?}",
        res.lua_logs
    );
    assert_eq!(
        res.resolved_variables.get("chat_meta").map(String::as_str),
        Some("msg-u1|msg-u1|1700000000000|msg-u1|msg-u1|true")
    );
    assert_eq!(
        res.resolved_variables.get("after_set").map(String::as_str),
        Some("msg-u1|msg-u1|1700000000000|nil|nil|nil|nil|nil|brand-new")
    );
    assert_eq!(
        res.resolved_variables.get("last_after_cut").map(String::as_str),
        Some("Alt Greeting One")
    );

    // 2. alertInput rejects non-primitive defaultValue (table) cleanly.
    let bad_input_doc = WorkspaceDocument {
        kind: ArtifactKind::Charx,
        lua_triggers: vec![LuaTriggerItem {
            id: "lua_bad_inp".into(),
            file_path: "scripts/lua/bad.lua".into(),
            name: "bad".into(),
            event: "output".into(),
            content: r#"function onOutput(id) alertInput(id, "Prompt", { a = 1 }) end"#.into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let bad_res = simulate_document(
        &bad_input_doc,
        &SimulateRequest {
            mode: "editoutput".into(),
            message: "hi".into(),
            ..Default::default()
        },
    );
    assert!(
        bad_res
            .lua_error
            .as_deref()
            .is_some_and(|e| e.contains("defaultValue")),
        "expected defaultValue type error, got: {:?}",
        bad_res.lua_error
    );

    // 3. chatML balanced nested <Thoughts> removal matches upstream RisuAI/Uimori.
    let chatml_doc = WorkspaceDocument {
        kind: ArtifactKind::Risup,
        prompts: vec![PromptBlockItem {
            id: "p_chatml".into(),
            file_path: "prompts/chatml.md".into(),
            block_type: "chatML".into(),
            role: Some("system".into()),
            text: concat!(
                "<|im_start|>assistant\n",
                "<Thoughts>outer<Thoughts>inner</Thoughts>tail</Thoughts>Hello",
                "<Thoughts></Thoughts> World",
                "<|im_end|>\n",
                "<|im_start|>user\n",
                "Keep <Thoughts>unclosed thought",
                "<|im_end|>"
            )
            .into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let chatml_res = simulate_document(
        &chatml_doc,
        &SimulateRequest {
            mode: "editoutput".into(),
            message: "test".into(),
            ..Default::default()
        },
    );
    assert_eq!(chatml_res.compiled_messages.len(), 2);
    assert_eq!(chatml_res.compiled_messages[0].role, "assistant");
    assert_eq!(chatml_res.compiled_messages[0].content, "Hello World");
    assert_eq!(chatml_res.compiled_messages[1].role, "user");
    assert_eq!(
        chatml_res.compiled_messages[1].content,
        "Keep <Thoughts>unclosed thought"
    );
}

#[test]
fn rapidcbs_panpka_setvar_reset_and_per_entry_lore_decorators_match_uimori_v1_and_risuai_2026_12() {
    use uifumi_core::workspace::{
        ArtifactKind, AssetEntry, GreetingItem, LorebookItem, WorkspaceManifest,
    };

    // 1. Uimori #626 + RapidCBS: first-match defaultVariables, omitted {{setvar::x}} override
    //    reset vs explicit empty {{setvar::x::}}, Lua setChatVar(id, 'x', nil) fallback, and
    //    RapidCBS panpka fixes (lazy #when, #func/call::/return, opaque #pure, #code, ms date,
    //    firstmsgindex, assetlist, messageunixtimearray, metadata, no __proto__ leak).
    let doc = WorkspaceDocument {
        kind: ArtifactKind::Charx,
        manifest: WorkspaceManifest {
            name: "RapidBot".into(),
            ai_model: Some("claude-3-5-sonnet".into()),
            max_context: Some(128_000),
            ..Default::default()
        },
        variables: "x=card_first\nx=card_second\nkeep=default_keep\n".into(),
        first_message: "Primary".into(),
        greetings: vec![GreetingItem {
            id: "g0".into(),
            file_path: "greetings/01.md".into(),
            title: "Alt".into(),
            content: "Alt Zero".into(),
        }],
        assets: vec![AssetEntry {
            name: "bg_hall".into(),
            path: "assets/other/bg_hall.webp".into(),
            ext: "webp".into(),
            aliases: vec![],
            size_bytes: 16,
            is_icon: false,
        }],
        lua_triggers: vec![LuaTriggerItem {
            id: "lua_reset".into(),
            name: "lua_reset".into(),
            event: "output".into(),
            content: r#"
function onOutput(id)
    setChatVar(id, "lua_before", getChatVar(id, "x"))
    setChatVar(id, "x", nil)
    setChatVar(id, "lua_after_nil", getChatVar(id, "x"))
    setChatVar(id, "lua_missing", getChatVar(id, "never_defined"))
end
"#
            .into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let cbs_probe = concat!(
        "missing={{getvar::missing}}|",
        "reset={{setvar::x::over}}{{setvar::x}}{{getvar::x}}|",
        "empty={{setvar::x::}}[{{getvar::x}}]|",
        "cond={{setvar::x}}{{setdefaultvar::x}}{{setdefaultvar::keep}}{{getvar::x}}/{{getvar::keep}}|",
        "lazy={{#when::1}}{{settempvar::t::a}}{{:else}}{{settempvar::t::b}}{{/when}}{{tempvar::t}}|",
        "func={{#func greet}}Hi {{arg::1}}!{{/func}}{{call::greet::Nia}}|",
        "pure={{#pure}}{{call::greet::Nia}}{{/pure}}|",
        "code={{#code}}a\\nb{{/code}}|",
        "proto={{tempvar::toString}}/{{settempvar::__proto__::ok}}{{tempvar::__proto__}}|",
        "date={{date::YYYY::1700000000000}}|",
        "fm={{firstmsgindex}}|",
        "assets={{assetlist}}|",
        "times={{messageunixtimearray}}|",
        "meta={{metadata::major}}/{{prefillsupported}}"
    );

    let res = simulate_document(
        &doc,
        &SimulateRequest {
            mode: "editoutput".into(),
            input_text: Some(cbs_probe.into()),
            greeting_index: Some(0),
            variables: BTreeMap::from([
                ("x".into(), "initial_override".into()),
                ("keep".into(), "yes".into()),
            ]),
            chat_history: vec![
                uifumi_core::simulate::SimChatMessage {
                    role: "user".into(),
                    content: "Hi".into(),
                    id: Some("m1".into()),
                    time: Some(1_700_000_000_000),
                },
                uifumi_core::simulate::SimChatMessage {
                    role: "char".into(),
                    content: "Hello".into(),
                    id: Some("m2".into()),
                    time: Some(1_700_000_060_000),
                },
            ],
            ..Default::default()
        },
    );
    assert_eq!(res.lua_error, None, "lua_error={:?}", res.lua_error);
    assert_eq!(
        res.resolved_variables.get("lua_before").map(String::as_str),
        Some("initial_override")
    );
    assert_eq!(
        res.resolved_variables
            .get("lua_after_nil")
            .map(String::as_str),
        Some("card_first")
    );
    assert_eq!(
        res.resolved_variables
            .get("lua_missing")
            .map(String::as_str),
        Some("null")
    );
    assert_eq!(
        res.after_cbs,
        concat!(
            "missing=null|",
            "reset=card_first|",
            "empty=[]|",
            "cond=card_first/yes|",
            "lazy=a|",
            "func=Hi Nia!|",
            "pure={{call::greet::Nia}}|",
            "code=a\nb|",
            "proto=/ok|",
            "date=2023|",
            "fm=0|",
            "assets=[\"bg_hall\"]|",
            "times=[\"1700000000000\",\"1700000060000\"]|",
            "meta=2026/1"
        )
    );

    // 2. Lorebook PR #1552 (Uimori #642): per-entry @@keep_activate_after_match and
    //    @@dont_activate_after_match persist across turns without leaking to later entries.
    let lore_doc = WorkspaceDocument {
        kind: ArtifactKind::Charx,
        variables: "x=fallback_val\n".into(),
        first_message: "Val={{getvar::x}}".into(),
        lorebook: vec![
            LorebookItem {
                id: "lore_ka".into(),
                file_path: "lorebook/ka.md".into(),
                comment: "KeepActive".into(),
                keys: "trigger_ka".into(),
                insert_order: 10,
                content: "@@keep_activate_after_match\nSticky lore".into(),
                ..Default::default()
            },
            LorebookItem {
                id: "lore_da".into(),
                file_path: "lorebook/da.md".into(),
                comment: "OneShot".into(),
                keys: "trigger_da".into(),
                insert_order: 20,
                content: "@@dont_activate_after_match\nOne-shot lore".into(),
                ..Default::default()
            },
            LorebookItem {
                id: "lore_plain".into(),
                file_path: "lorebook/plain.md".into(),
                comment: "NormalAfter".into(),
                keys: "trigger_plain".into(),
                insert_order: 30,
                content: "Normal lore".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let scenario = TestScenario {
        name: "lore_decorators_and_reset".into(),
        scan_depth: Some(1),
        variables: BTreeMap::from([("x".into(), "override".into())]),
        turns: vec![
            TestTurn {
                name: Some("turn1_match_all_and_reset_x".into()),
                user: "trigger_ka trigger_da trigger_plain".into(),
                input_text: Some("{{setvar::x}}T1={{getvar::x}}".into()),
                expect: uifumi_core::test_runner::TurnExpectation {
                    active_lore_contains: vec![
                        "KeepActive".into(),
                        "OneShot".into(),
                        "NormalAfter".into(),
                    ],
                    output_contains: vec!["T1=fallback_val".into()],
                    ..Default::default()
                },
                ..Default::default()
            },
            TestTurn {
                name: Some("turn2_ka_stays_da_suppressed_normal_not_leaked".into()),
                user: "trigger_da unrelated".into(),
                input_text: Some("T2={{getvar::x}}".into()),
                expect: uifumi_core::test_runner::TurnExpectation {
                    active_lore_contains: vec!["KeepActive".into()],
                    active_lore_not_contains: vec!["OneShot".into(), "NormalAfter".into()],
                    output_contains: vec!["T2=fallback_val".into()],
                    ..Default::default()
                },
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let report = run_document_tests(&lore_doc, Path::new("."), None, Some(&[scenario])).unwrap();
    assert!(
        report.ok,
        "expected per-entry lore decorators + setvar reset scenario to pass: {report:#?}"
    );
    assert_eq!(report.passed_scenarios, 1);
    assert!(
        !report.scenarios[0].turns[0]
            .resolved_variables
            .contains_key("__internal_ka_lore_plain"),
        "keep_activate_after_match must not leak to subsequent entries"
    );
    assert!(
        !report.scenarios[0].turns[0]
            .resolved_variables
            .contains_key("__internal_da_lore_plain"),
        "dont_activate_after_match must not leak to subsequent entries"
    );
}
