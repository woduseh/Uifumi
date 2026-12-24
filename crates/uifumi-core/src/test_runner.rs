use crate::{
    simulate::{simulate_turn_with_overrides, SimChatMessage, SimulateRequest, SimulationState},
    workspace::{load_workspace, WorkspaceDocument},
    Result, UifumiError,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn deserialize_yaml_string_map<'de, D>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = Option::<BTreeMap<String, Value>>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    if let Some(map) = opt {
        for (k, v) in map {
            let s = match v {
                Value::String(s) => s,
                Value::Null => String::new(),
                other => other.to_string(),
            };
            out.insert(k, s);
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnExpectation {
    #[serde(default, deserialize_with = "deserialize_yaml_string_map")]
    pub vars: BTreeMap<String, String>,
    #[serde(default)]
    pub output_contains: Vec<String>,
    #[serde(default)]
    pub output_not_contains: Vec<String>,
    #[serde(default)]
    pub prompt_contains: Vec<String>,
    #[serde(default)]
    pub prompt_not_contains: Vec<String>,
    #[serde(default)]
    pub active_lore_contains: Vec<String>,
    #[serde(default)]
    pub active_lore_not_contains: Vec<String>,
    #[serde(default)]
    pub applied_regex_contains: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_unexpanded_cbs: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_lua_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestTurn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, alias = "message")]
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua_event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_mock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting_index: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_yaml_string_map")]
    pub variables: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_yaml_string_map")]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    pub expect: TurnExpectation,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestScenario {
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_depth: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_recursion: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_lua: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_mock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting_index: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_yaml_string_map")]
    pub variables: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_yaml_string_map")]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    pub chat_history: Vec<SimChatMessage>,
    #[serde(default)]
    pub turns: Vec<TestTurn>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum TestSuiteFile {
    Document {
        #[allow(dead_code)]
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        scenarios: Vec<TestScenario>,
    },
    List(Vec<TestScenario>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct TurnRunReport {
    pub turn_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub name: Option<String>,
    pub user: String,
    pub ok: bool,
    pub failures: Vec<String>,
    pub after_regex: String,
    pub active_lore: Vec<String>,
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub resolved_variables: BTreeMap<String, String>,
    pub estimated_tokens: usize,
    pub unexpanded_cbs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ScenarioRunReport {
    pub name: String,
    pub suite_file: String,
    pub ok: bool,
    pub turn_count: usize,
    pub passed_turns: usize,
    pub failed_turns: usize,
    pub turns: Vec<TurnRunReport>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct TestSuiteReport {
    pub ok: bool,
    pub suite_files: Vec<String>,
    pub scenario_count: usize,
    pub passed_scenarios: usize,
    pub failed_scenarios: usize,
    pub scenarios: Vec<ScenarioRunReport>,
}

fn collect_yaml_files_in_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "yaml" || ext == "yml" {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

pub fn discover_test_suites(
    workspace_dir: &Path,
    suite_path: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    if let Some(raw) = suite_path {
        let resolved = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            workspace_dir.join(raw)
        };
        if resolved.is_file() {
            return Ok(vec![resolved]);
        }
        if resolved.is_dir() {
            return collect_yaml_files_in_dir(&resolved);
        }
        return Err(UifumiError::Format(format!(
            "테스트 스위트 경로를 찾을 수 없습니다: {}",
            resolved.display()
        )));
    }

    let tests_dir = workspace_dir.join(".uifumi").join("tests");
    if !tests_dir.is_dir() {
        return Ok(Vec::new());
    }
    collect_yaml_files_in_dir(&tests_dir)
}

fn parse_suite_file(path: &Path) -> Result<Vec<TestScenario>> {
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let parsed: TestSuiteFile = crate::frontmatter::deserialize_yaml_safe(&raw).map_err(|e| {
        UifumiError::Yaml(format!(
            "테스트 스위트 YAML 파싱 오류 ({}): {e}",
            path.display()
        ))
    })?;
    Ok(match parsed {
        TestSuiteFile::Document { scenarios, .. } => scenarios,
        TestSuiteFile::List(scenarios) => scenarios,
    })
}

fn run_single_scenario(
    doc: &WorkspaceDocument,
    suite_file: &str,
    scenario: &TestScenario,
    scenario_idx: usize,
) -> ScenarioRunReport {
    let scenario_name = if scenario.name.trim().is_empty() {
        format!("scenario_{}", scenario_idx + 1)
    } else {
        scenario.name.clone()
    };

    let mut running_vars = scenario.variables.clone();
    let mut running_toggles = scenario.toggles.clone();
    let mut history = scenario.chat_history.clone();
    let mut state = SimulationState::new(scenario.seed);

    let base_mode = scenario
        .mode
        .clone()
        .unwrap_or_else(|| "editdisplay".to_string());
    let base_user = scenario
        .user_name
        .clone()
        .unwrap_or_else(|| "User".to_string());
    let base_run_lua = scenario.run_lua.unwrap_or(true);
    let base_recursion = scenario.enable_recursion.unwrap_or(false);

    let mut turn_reports = Vec::with_capacity(scenario.turns.len());
    let mut passed_turns = 0usize;
    let mut failed_turns = 0usize;

    for (idx, turn) in scenario.turns.iter().enumerate() {
        for (k, v) in &turn.variables {
            running_vars.insert(k.clone(), v.clone());
        }
        for (k, v) in &turn.toggles {
            running_toggles.insert(k.clone(), v.clone());
        }

        let sim_req = SimulateRequest {
            message: turn.user.clone(),
            mode: turn.mode.clone().unwrap_or_else(|| base_mode.clone()),
            user_name: base_user.clone(),
            variables: running_vars.clone(),
            toggles: running_toggles.clone(),
            input_text: turn.input_text.clone(),
            prompt_id: None,
            run_lua: base_run_lua,
            lua_event: turn.lua_event.clone(),
            chat_history: history.clone(),
            persona_prompt: scenario.persona_prompt.clone(),
            author_note: scenario.author_note.clone(),
            scan_depth: scenario.scan_depth,
            enable_recursion: base_recursion,
            seed: scenario.seed,
            llm_mock: turn
                .llm_mock
                .clone()
                .or_else(|| scenario.llm_mock.clone()),
            greeting_index: turn.greeting_index.or(scenario.greeting_index),
        };

        let (res, next_overrides) = simulate_turn_with_overrides(doc, &sim_req, &mut state);
        let mut failures = Vec::new();
        let exp = &turn.expect;

        for (var_name, expected_val) in &exp.vars {
            let actual = res
                .resolved_variables
                .get(var_name)
                .map(String::as_str)
                .unwrap_or("");
            if actual != expected_val {
                failures.push(format!(
                    "vars.{var_name}: 기대값 '{expected_val}' != 실제값 '{actual}'"
                ));
            }
        }

        for needle in &exp.output_contains {
            if !res.after_regex.contains(needle) {
                failures.push(format!("output_contains 누락: '{needle}'"));
            }
        }
        for needle in &exp.output_not_contains {
            if res.after_regex.contains(needle) {
                failures.push(format!("output_not_contains 위반: '{needle}' 포함됨"));
            }
        }

        if !exp.prompt_contains.is_empty() || !exp.prompt_not_contains.is_empty() {
            let compiled_joined = res
                .compiled_messages
                .iter()
                .map(|m| format!("{}: {}", m.role, m.content))
                .collect::<Vec<_>>()
                .join("\n");
            let prompt_hay = format!("{compiled_joined}\n{}", res.after_cbs);
            for needle in &exp.prompt_contains {
                if !prompt_hay.contains(needle) {
                    failures.push(format!("prompt_contains 누락: '{needle}'"));
                }
            }
            for needle in &exp.prompt_not_contains {
                if prompt_hay.contains(needle) {
                    failures.push(format!("prompt_not_contains 위반: '{needle}' 포함됨"));
                }
            }
        }

        for needle in &exp.active_lore_contains {
            let found = res.active_lore.iter().any(|l| {
                l.comment == *needle || l.file_path == *needle || l.comment.contains(needle)
            });
            if !found {
                failures.push(format!("active_lore_contains 누락: '{needle}'"));
            }
        }
        for needle in &exp.active_lore_not_contains {
            let found = res.active_lore.iter().any(|l| {
                l.comment == *needle || l.file_path == *needle || l.comment.contains(needle)
            });
            if found {
                failures.push(format!("active_lore_not_contains 위반: '{needle}' 활성화됨"));
            }
        }

        for needle in &exp.applied_regex_contains {
            let found = res
                .applied_regex
                .iter()
                .any(|r| r == needle || r.contains(needle));
            if !found {
                failures.push(format!("applied_regex_contains 누락: '{needle}'"));
            }
        }

        if exp.no_unexpanded_cbs == Some(true) && !res.unexpanded_cbs.is_empty() {
            failures.push(format!(
                "미치환 CBS 감지: {}",
                res.unexpanded_cbs.join(", ")
            ));
        }

        if exp.no_lua_error == Some(true) {
            if let Some(ref err) = res.lua_error {
                failures.push(format!("Lua 오류 발생: {err}"));
            }
        }

        if let Some(max_tok) = exp.max_tokens {
            if res.estimated_tokens > max_tok {
                failures.push(format!(
                    "토큰 상한 초과: {} > {}",
                    res.estimated_tokens, max_tok
                ));
            }
        }

        let turn_ok = failures.is_empty();
        if turn_ok {
            passed_turns += 1;
        } else {
            failed_turns += 1;
        }

        running_vars = next_overrides;
        if !turn.user.is_empty() {
            history.push(SimChatMessage {
                role: "user".into(),
                content: turn.user.clone(),
                ..Default::default()
            });
        }
        let assistant_msg = turn
            .assistant_reply
            .clone()
            .unwrap_or_else(|| res.after_regex.clone());
        if !assistant_msg.is_empty() {
            history.push(SimChatMessage {
                role: "assistant".into(),
                content: assistant_msg,
                ..Default::default()
            });
        }

        turn_reports.push(TurnRunReport {
            turn_index: idx + 1,
            name: turn.name.clone(),
            user: turn.user.clone(),
            ok: turn_ok,
            failures,
            after_regex: res.after_regex,
            active_lore: res.active_lore.into_iter().map(|l| l.comment).collect(),
            resolved_variables: res.resolved_variables,
            estimated_tokens: res.estimated_tokens,
            unexpanded_cbs: res.unexpanded_cbs,
        });
    }

    ScenarioRunReport {
        name: scenario_name,
        suite_file: suite_file.to_string(),
        ok: failed_turns == 0,
        turn_count: turn_reports.len(),
        passed_turns,
        failed_turns,
        turns: turn_reports,
    }
}

pub fn run_document_tests(
    doc: &WorkspaceDocument,
    workspace_dir: &Path,
    suite_path: Option<&Path>,
    inline_scenarios: Option<&[TestScenario]>,
) -> Result<TestSuiteReport> {
    let mut suite_files = Vec::new();
    let mut scenario_reports = Vec::new();

    if let Some(scenarios) = inline_scenarios.filter(|s| !s.is_empty()) {
        suite_files.push("<inline>".to_string());
        for (idx, sc) in scenarios.iter().enumerate() {
            scenario_reports.push(run_single_scenario(doc, "<inline>", sc, idx));
        }
    } else {
        let files = discover_test_suites(workspace_dir, suite_path)?;
        for file in files {
            let rel_display = file
                .strip_prefix(workspace_dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| file.to_string_lossy().to_string());
            suite_files.push(rel_display.clone());
            let scenarios = parse_suite_file(&file)?;
            for (idx, sc) in scenarios.iter().enumerate() {
                scenario_reports.push(run_single_scenario(doc, &rel_display, sc, idx));
            }
        }
    }

    let scenario_count = scenario_reports.len();
    let passed_scenarios = scenario_reports.iter().filter(|s| s.ok).count();
    let failed_scenarios = scenario_count - passed_scenarios;

    Ok(TestSuiteReport {
        ok: failed_scenarios == 0,
        suite_files,
        scenario_count,
        passed_scenarios,
        failed_scenarios,
        scenarios: scenario_reports,
    })
}

pub fn run_workspace_tests(
    workspace_dir: &Path,
    suite_path: Option<&Path>,
    inline_scenarios: Option<&[TestScenario]>,
) -> Result<TestSuiteReport> {
    let doc = load_workspace(workspace_dir)?;
    run_document_tests(&doc, workspace_dir, suite_path, inline_scenarios)
}

pub fn format_test_report_text(report: &TestSuiteReport) -> String {
    if report.scenario_count == 0 {
        return "실행할 시나리오 테스트(.uifumi/tests/*.yaml)가 없습니다.".to_string();
    }
    let mut lines = Vec::new();
    lines.push(format!(
        "{} 시나리오 {}/{} 통과 (파일 {}개)",
        if report.ok { "[PASS]" } else { "[FAIL]" },
        report.passed_scenarios,
        report.scenario_count,
        report.suite_files.len()
    ));
    for sc in &report.scenarios {
        lines.push(format!(
            "  {} {} ({}) — 턴 {}/{}",
            if sc.ok { "✓" } else { "✗" },
            sc.name,
            sc.suite_file,
            sc.passed_turns,
            sc.turn_count
        ));
        for t in &sc.turns {
            if !t.ok {
                let label = t
                    .name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&t.user);
                lines.push(format!("    Turn {} ({}):", t.turn_index, label));
                for f in &t.failures {
                    lines.push(format!("      - {f}"));
                }
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        doctor::verify_workspace_roundtrip,
        workspace::{
            init_workspace, save_workspace, ArtifactKind, LorebookItem, LuaTriggerItem, RegexItem,
        },
    };

    #[test]
    fn multiturn_yaml_suite_carries_state_validates_assertions_and_keeps_doctor_zero_drift() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("test_bot");
        init_workspace(&ws, ArtifactKind::Charx, "TestBot").unwrap();

        let mut doc = load_workspace(&ws).unwrap();
        doc.variables = "gold=10\n".into();
        doc.first_message = "Gold={{getvar::gold}} Last={{lastmessage}}".into();
        doc.lorebook.push(LorebookItem {
            id: "l_shop".into(),
            comment: "Shop".into(),
            keys: "shop".into(),
            insert_order: 100,
            mode: "normal".into(),
            position: "before_char".into(),
            probability: 100,
            content: "Welcome to the merchant shop!".into(),
            ..Default::default()
        });
        doc.lua_triggers.push(LuaTriggerItem {
            id: "t_earn".into(),
            trigger_id: "t_earn".into(),
            name: "earn_gold".into(),
            event: "display".into(),
            content: r#"
local g = tonumber(getChatVar('id', 'gold') or '0') or 0
setChatVar('id', 'gold', tostring(g + 5))
"#
            .into(),
            ..Default::default()
        });
        doc.regex_scripts.push(RegexItem {
            id: "r_tag".into(),
            comment: "Gold badge".into(),
            regex_type: "editdisplay".into(),
            in_pattern: r"Gold=(\d+)".into(),
            out_pattern: "[GOLD:$1]".into(),
            ..Default::default()
        });
        save_workspace(&ws, &doc).unwrap();

        let tests_dir = ws.join(".uifumi").join("tests");
        fs::create_dir_all(&tests_dir).unwrap();
        let suite_yaml = r#"
name: smoke
scenarios:
  - name: gold_accumulation
    turns:
      - name: enter_shop
        user: "visit the shop"
        expect:
          vars:
            gold: 15
          output_contains:
            - "[GOLD:15]"
            - "Last=visit the shop"
          prompt_contains:
            - "Welcome to the merchant shop!"
          active_lore_contains:
            - "Shop"
          applied_regex_contains:
            - "Gold badge"
          no_unexpanded_cbs: true
          no_lua_error: true
          max_tokens: 500
      - name: second_turn
        user: "keep walking"
        expect:
          vars:
            gold: 20
          output_contains:
            - "[GOLD:20]"
          active_lore_contains:
            - "Shop"
          no_unexpanded_cbs: true
  - name: intentional_failure
    turns:
      - user: "hi"
        expect:
          vars:
            gold: 999
          output_contains:
            - "NEVER_PRESENT"
"#;
        fs::write(tests_dir.join("01_smoke.yaml"), suite_yaml).unwrap();

        let report = run_workspace_tests(&ws, None, None).unwrap();
        assert!(!report.ok);
        assert_eq!(report.scenario_count, 2);
        assert_eq!(report.passed_scenarios, 1);
        assert_eq!(report.failed_scenarios, 1);
        assert!(report.scenarios[0].ok);
        assert_eq!(report.scenarios[0].passed_turns, 2);
        assert!(!report.scenarios[1].ok);
        assert_eq!(report.scenarios[1].turns[0].failures.len(), 2);

        let rt = verify_workspace_roundtrip(&ws).unwrap();
        assert!(rt.ok, "doctor drifts with .uifumi/tests present: {:?}", rt.drifts);
        assert!(rt.drifts.is_empty());
    }
}
