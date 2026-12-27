pub(crate) mod cbs_eval;
mod lore;
pub(crate) mod lore_decorators;
mod prompt;
mod regex_engine;
mod turn;

pub use cbs_eval::eval_cbs_text;
pub(crate) use lore::parse_lore_regex_spec;
pub(crate) use lore_decorators::parse_lore_decorators;
pub(crate) use regex_engine::compile_cached_regex;
pub use regex_engine::{replace_all_js_style, replace_js_style, simulate_single_regex};

use crate::{
    cbs::{normalize_fn, parse_cbs_cst, CbsNode},
    lua_eval::TriggerTrace,
    workspace::{load_workspace, WorkspaceDocument},
    Result,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use turn::{TurnCbs, TurnInput};

#[derive(Clone, Copy, Default)]
pub(crate) struct SimulationState {
    pub seed: u64,
    pub unix_time: u64,
    pub cbs_counter: u64,
    pub lua_rng: u64,
}

impl SimulationState {
    pub fn new(seed: Option<u64>) -> Self {
        const REPLAY_EPOCH: u64 = 946_684_800; // 2000-01-01 00:00:00 UTC
        if let Some(seed) = seed {
            return Self {
                seed,
                unix_time: REPLAY_EPOCH,
                lua_rng: seed,
                cbs_counter: 0,
            };
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            unix_time: now.as_secs(),
            lua_rng: now.as_nanos() as u64,
            ..Self::default()
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SimChatMessage {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable, type = "number | null"))]
    pub time: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct CompiledPromptMessage {
    pub role: String,
    pub content: String,
    pub source: String,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SimulateRequest {
    #[serde(default)]
    pub message: String,
    #[serde(default = "default_sim_mode")]
    pub mode: String,
    #[serde(default = "default_user_name")]
    pub user_name: String,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub input_text: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub prompt_id: Option<String>,
    #[serde(default = "default_true")]
    pub run_lua: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub lua_event: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub chat_history: Vec<SimChatMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub persona_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub author_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub scan_depth: Option<usize>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub enable_recursion: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable, type = "number"))]
    pub seed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub llm_mock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable, type = "number | null"))]
    pub greeting_index: Option<i64>,
}

impl Default for SimulateRequest {
    fn default() -> Self {
        Self {
            message: String::new(),
            mode: default_sim_mode(),
            user_name: default_user_name(),
            variables: BTreeMap::new(),
            toggles: BTreeMap::new(),
            input_text: None,
            prompt_id: None,
            run_lua: true,
            lua_event: None,
            chat_history: Vec::new(),
            persona_prompt: None,
            author_note: None,
            scan_depth: None,
            enable_recursion: false,
            seed: None,
            llm_mock: None,
            greeting_index: None,
        }
    }
}

fn default_sim_mode() -> String {
    "editdisplay".into()
}

fn default_user_name() -> String {
    "User".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ActivatedLore {
    pub comment: String,
    pub file_path: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub insert_order: i64,
    pub reason: String,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SimulatedPromptBlock {
    pub id: String,
    pub file_path: String,
    #[serde(rename = "type")]
    pub block_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
    pub active: bool,
    pub rendered_text: String,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SimulateCaseOverride {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    pub input_text: Option<String>,
    #[serde(default)]
    pub prompt_id: Option<String>,
    #[serde(default)]
    pub run_lua: Option<bool>,
    #[serde(default)]
    pub lua_event: Option<String>,
    #[serde(default)]
    pub chat_history: Option<Vec<SimChatMessage>>,
    #[serde(default)]
    pub persona_prompt: Option<String>,
    #[serde(default)]
    pub author_note: Option<String>,
    #[serde(default)]
    pub scan_depth: Option<usize>,
    #[serde(default)]
    pub enable_recursion: Option<bool>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub llm_mock: Option<String>,
    #[serde(default)]
    pub greeting_index: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SimulateResult {
    pub active_lore: Vec<ActivatedLore>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub prompt_blocks: Vec<SimulatedPromptBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub compiled_messages: Vec<CompiledPromptMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub unexpanded_cbs: Vec<String>,
    pub before_text: String,
    pub after_lua: String,
    pub after_cbs: String,
    pub after_regex: String,
    pub applied_regex: Vec<String>,
    pub lua_logs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub lua_error: Option<String>,
    #[serde(default)]
    pub trigger_traces: Vec<TriggerTrace>,
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub resolved_variables: BTreeMap<String, String>,
    pub estimated_tokens: usize,
}

pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let chars = text.chars().count();
    ((chars as f64) / 3.2).ceil() as usize
}

pub fn simulate_workspace(workspace_dir: &Path, req: &SimulateRequest) -> Result<SimulateResult> {
    let doc = load_workspace(workspace_dir)?;
    Ok(simulate_document(&doc, req))
}

pub fn simulate_workspace_batch(
    workspace_dir: &Path,
    base_req: &SimulateRequest,
    cases: &[SimulateCaseOverride],
) -> Result<Vec<(String, SimulateResult)>> {
    let doc = load_workspace(workspace_dir)?;
    Ok(simulate_document_batch(&doc, base_req, cases))
}

pub fn simulate_document_batch(
    doc: &WorkspaceDocument,
    base_req: &SimulateRequest,
    cases: &[SimulateCaseOverride],
) -> Vec<(String, SimulateResult)> {
    cases
        .iter()
        .enumerate()
        .map(|(idx, c)| {
            let mut variables = base_req.variables.clone();
            for (k, v) in &c.variables {
                variables.insert(k.clone(), v.clone());
            }
            let mut toggles = base_req.toggles.clone();
            for (k, v) in &c.toggles {
                toggles.insert(k.clone(), v.clone());
            }
            let merged = SimulateRequest {
                message: c.message.clone().unwrap_or_else(|| base_req.message.clone()),
                mode: c.mode.clone().unwrap_or_else(|| base_req.mode.clone()),
                user_name: c
                    .user_name
                    .clone()
                    .unwrap_or_else(|| base_req.user_name.clone()),
                variables,
                toggles,
                input_text: c
                    .input_text
                    .clone()
                    .or_else(|| base_req.input_text.clone()),
                prompt_id: c
                    .prompt_id
                    .clone()
                    .or_else(|| base_req.prompt_id.clone()),
                run_lua: c.run_lua.unwrap_or(base_req.run_lua),
                lua_event: c.lua_event.clone().or_else(|| base_req.lua_event.clone()),
                chat_history: c
                    .chat_history
                    .clone()
                    .unwrap_or_else(|| base_req.chat_history.clone()),
                persona_prompt: c
                    .persona_prompt
                    .clone()
                    .or_else(|| base_req.persona_prompt.clone()),
                author_note: c
                    .author_note
                    .clone()
                    .or_else(|| base_req.author_note.clone()),
                scan_depth: c.scan_depth.or(base_req.scan_depth),
                enable_recursion: c.enable_recursion.unwrap_or(base_req.enable_recursion),
                seed: c.seed.or(base_req.seed),
                llm_mock: c.llm_mock.clone().or_else(|| base_req.llm_mock.clone()),
                greeting_index: c.greeting_index.or(base_req.greeting_index),
            };
            let label = if c.label.trim().is_empty() {
                format!("case_{}", idx + 1)
            } else {
                c.label.clone()
            };
            (label, simulate_document(doc, &merged))
        })
        .collect()
}

fn record_unexpanded_cbs(raw: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    let trimmed = raw.trim();
    if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
        out.push(trimmed.to_string());
    }
}

fn collect_unexpanded_cbs_from_nodes(
    text: &str,
    nodes: &[CbsNode],
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    for node in nodes {
        match node {
            CbsNode::Text { .. } | CbsNode::Comment { .. } => {}
            CbsNode::StrayCloser { span, .. } | CbsNode::StrayElse { span } => {
                record_unexpanded_cbs(span.slice(text), seen, out);
            }
            CbsNode::Block {
                open_span,
                close_span,
                then_body,
                else_body,
                ..
            } => {
                if close_span.is_none() {
                    record_unexpanded_cbs(open_span.slice(text), seen, out);
                }
                collect_unexpanded_cbs_from_nodes(text, then_body, seen, out);
                if let Some(eb) = else_body {
                    collect_unexpanded_cbs_from_nodes(text, eb, seen, out);
                }
            }
            CbsNode::Macro {
                span,
                inner_span,
                segments,
                closed,
            } => {
                if !closed {
                    record_unexpanded_cbs(span.slice(text), seen, out);
                    continue;
                }
                let head = if let Some(first) = segments.first() {
                    normalize_fn(first.span.slice(text))
                } else {
                    normalize_fn(inner_span.slice(text))
                };
                if matches!(
                    head.as_str(),
                    "raw"
                        | "img"
                        | "image"
                        | "video"
                        | "audio"
                        | "bgm"
                        | "emotion"
                        | "asset"
                        | "bg"
                        | "videoimg"
                        | "path"
                        | "inlay"
                        | "inlayed"
                        | "inlayeddata"
                        | "source"
                        | "button"
                        | "risu"
                        | "tex"
                        | "latex"
                        | "katex"
                        | "ruby"
                        | "furigana"
                        | "codeblock"
                        | "bkspc"
                        | "erase"
                        | "hiddenkey"
                ) {
                    continue;
                }
                record_unexpanded_cbs(span.slice(text), seen, out);
            }
        }
    }
}

fn collect_unexpanded_cbs(
    after_regex: &str,
    compiled_messages: &[CompiledPromptMessage],
) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    if after_regex.contains("{{") {
        let nodes = parse_cbs_cst(after_regex);
        collect_unexpanded_cbs_from_nodes(after_regex, &nodes, &mut seen, &mut out);
    }
    for msg in compiled_messages {
        if msg.content.contains("{{") {
            let nodes = parse_cbs_cst(&msg.content);
            collect_unexpanded_cbs_from_nodes(&msg.content, &nodes, &mut seen, &mut out);
        }
    }
    out
}

pub fn simulate_document(doc: &WorkspaceDocument, req: &SimulateRequest) -> SimulateResult {
    simulate_turn_with_overrides(doc, req, &mut SimulationState::new(req.seed)).0
}

pub(crate) fn simulate_turn_with_overrides(
    doc: &WorkspaceDocument,
    req: &SimulateRequest,
    state: &mut SimulationState,
) -> (SimulateResult, BTreeMap<String, String>) {
    let input = TurnInput::new(doc, req);
    let before_text = input.before_text();
    let lua = input.run_lua(&before_text, state);
    let mut cbs = TurnCbs::new(&input, state, lua.vars);
    let (active_lore, lore) = lore::activate(&mut cbs);
    let (after_cbs, prompt_blocks) = prompt::render_text(&mut cbs, &before_text, &lua.text);
    let (after_regex, applied_regex) = regex_engine::apply_rules(&mut cbs, &after_cbs);

    // Prompt compilation can read and modify the turn's variables, but its
    // writes must not persist. Its draws still advance the scenario's RNG.
    let overrides = cbs.overrides.clone();
    let compiled_messages = prompt::compile(cbs, lore, &prompt_blocks);
    let unexpanded_cbs = collect_unexpanded_cbs(&after_regex, &compiled_messages);
    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&after_regex) + lore_tokens;
    let mut resolved_variables = input.defaults;
    for (k, v) in &overrides {
        resolved_variables.insert(k.clone(), v.clone());
    }

    (
        SimulateResult {
            active_lore,
            prompt_blocks,
            compiled_messages,
            unexpanded_cbs,
            before_text,
            after_lua: lua.text,
            after_cbs,
            after_regex,
            applied_regex,
            lua_logs: lua.logs,
            lua_error: lua.error,
            trigger_traces: lua.traces,
            resolved_variables,
            estimated_tokens,
        },
        overrides,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{
        ArtifactKind, LorebookItem, LuaTriggerItem, RegexItem, WorkspaceManifest,
    };

    #[test]
    fn evaluates_nested_when_else_calc_and_toggles() {
        let doc = WorkspaceDocument {
            workspace_dir: String::new(),
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Ui".into(),
                ..Default::default()
            },
            variables: "atk=10\nmood=calm\n".into(),
            toggles: "hud=상태창=select=끄기,켜기\n".into(),
            first_message: "{{#when::mood::vis::calm}}Power={{calc::$atk * 2 + 5}}{{#when::hud::tis::1}} [HUD ON]{{:else}} [HUD OFF]{{/when}}{{:else}}Angry{{/when}}".into(),
            ..Default::default()
        };

        let mut toggles = BTreeMap::new();
        toggles.insert("hud".into(), "1".into());
        let res = simulate_document(
            &doc,
            &SimulateRequest {
                toggles,
                ..Default::default()
            },
        );
        assert_eq!(res.after_cbs, "Power=25 [HUD ON]");

        let mut vars = BTreeMap::new();
        vars.insert("mood".into(), "busy".into());
        let res2 = simulate_document(
            &doc,
            &SimulateRequest {
                variables: vars,
                ..Default::default()
            },
        );
        assert_eq!(res2.after_cbs, "Angry");
    }

    #[test]
    fn fancy_regex_supports_lookahead_non_global_and_js_replacement_escapes() {
        let doc = WorkspaceDocument {
            workspace_dir: String::new(),
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Ui".into(),
                ..Default::default()
            },
            first_message: "A:10 B:20".into(),
            regex_scripts: vec![
                RegexItem {
                    comment: "first only".into(),
                    regex_type: "editRequest".into(),
                    flag: "".into(),
                    able_flag: true,
                    in_pattern: r"(\d+)".into(),
                    out_pattern: "[$1|$0|$`|$']".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let res = simulate_document(
            &doc,
            &SimulateRequest {
                mode: "editprocess".into(),
                ..Default::default()
            },
        );
        assert_eq!(res.after_regex, "A:[10|$0|A:| B:20] B:20");
        assert_eq!(res.applied_regex, vec!["first only".to_string()]);
    }

    #[test]
    fn separates_temp_vars_from_chat_vars_and_evaluates_each_directly() {
        let doc = WorkspaceDocument {
            workspace_dir: String::new(),
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Ui".into(),
                ..Default::default()
            },
            variables: "x=chat_val\n".into(),
            first_message: "{{settempvar::x::temp_val}}C={{getvar::x}} T={{gettempvar::x}} List={{#each a,b,c as it}}\n[{{slot::it}}]\n{{/each}}".into(),
            ..Default::default()
        };

        let res = simulate_document(&doc, &SimulateRequest::default());
        assert_eq!(res.after_cbs, "C=chat_val T=temp_val List=[a][b][c]");
        assert_eq!(
            res.resolved_variables.get("x").map(String::as_str),
            Some("chat_val")
        );
    }

    #[test]
    fn lorebook_respects_all_selective_logic_modes() {
        let make_lore = |comment: &str, logic: i64| LorebookItem {
            comment: comment.into(),
            keys: "sword".into(),
            secondary_keys: "fire, ice".into(),
            selective: true,
            selective_logic: Some(logic),
            mode: "normal".into(),
            content: comment.into(),
            ..Default::default()
        };
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            lorebook: vec![
                make_lore("and_any", 0),
                make_lore("not_all", 1),
                make_lore("not_any", 2),
                make_lore("and_all", 3),
            ],
            ..Default::default()
        };

        let one_sec = simulate_document(
            &doc,
            &SimulateRequest {
                message: "sword of fire".into(),
                ..Default::default()
            },
        );
        let names_one: Vec<&str> = one_sec
            .active_lore
            .iter()
            .map(|l| l.comment.as_str())
            .collect();
        assert_eq!(names_one, vec!["and_any", "not_all"]);

        let both_sec = simulate_document(
            &doc,
            &SimulateRequest {
                message: "sword of fire and ice".into(),
                ..Default::default()
            },
        );
        let names_both: Vec<&str> = both_sec
            .active_lore
            .iter()
            .map(|l| l.comment.as_str())
            .collect();
        assert_eq!(names_both, vec!["and_any", "and_all"]);

        let no_sec = simulate_document(
            &doc,
            &SimulateRequest {
                message: "plain sword".into(),
                ..Default::default()
            },
        );
        let names_none: Vec<&str> = no_sec
            .active_lore
            .iter()
            .map(|l| l.comment.as_str())
            .collect();
        assert_eq!(names_none, vec!["not_all", "not_any"]);
    }

    #[test]
    fn second_pass_cbs_evaluates_templates_emitted_by_regex_after_lua() {
        let doc = WorkspaceDocument {
            workspace_dir: String::new(),
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Ui".into(),
                ..Default::default()
            },
            variables: "hp=50\n".into(),
            first_message: "[HUD]".into(),
            lua_triggers: vec![LuaTriggerItem {
                id: "l1".into(),
                trigger_id: "l1".into(),
                name: "buff".into(),
                event: "display".into(),
                content: "setChatVar('id', 'hp', '90')".into(),
                ..Default::default()
            }],
            regex_scripts: vec![RegexItem {
                comment: "hud card".into(),
                regex_type: "editdisplay".into(),
                in_pattern: r"\[HUD\]".into(),
                out_pattern: "<div class=\"hud\">HP={{getvar::hp}} ({{#when::{{getvar::hp}}::>=::80}}OK{{:else}}LOW{{/when}})</div>".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let res = simulate_document(&doc, &SimulateRequest::default());
        assert_eq!(res.after_regex, "<div class=\"hud\">HP=90 (OK)</div>");
        assert_eq!(
            res.resolved_variables.get("hp").map(String::as_str),
            Some("90")
        );
    }

    #[test]
    fn evaluates_risup_prompt_blocks_and_batch_toggle_cases() {
        use crate::workspace::PromptBlockItem;
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risup,
            manifest: WorkspaceManifest {
                name: "Pheme".into(),
                ..Default::default()
            },
            toggles: "cot=추론=select=끄기,켜기\n".into(),
            prompts: vec![
                PromptBlockItem {
                    id: "p_core".into(),
                    file_path: "prompts/01-core.md".into(),
                    block_type: "plain".into(),
                    name: Some("Core".into()),
                    text: "{{settempvar::ver::6}}Core v{{gettempvar::ver}}".into(),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_cot".into(),
                    file_path: "prompts/02-cot.md".into(),
                    block_type: "cot".into(),
                    name: Some("CoT".into()),
                    text: "{{#when::cot::tis::1}}Think step by step (v{{gettempvar::ver}}){{/when}}".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let mut on_toggles = BTreeMap::new();
        on_toggles.insert("cot".into(), "1".into());
        let batch = simulate_document_batch(
            &doc,
            &SimulateRequest::default(),
            &[
                SimulateCaseOverride {
                    label: "cot_off".into(),
                    ..Default::default()
                },
                SimulateCaseOverride {
                    label: "cot_on".into(),
                    toggles: on_toggles,
                    ..Default::default()
                },
            ],
        );

        assert_eq!(batch.len(), 2);
        let (_, off_res) = &batch[0];
        assert_eq!(off_res.prompt_blocks.len(), 2);
        assert!(off_res.prompt_blocks[0].active);
        assert!(!off_res.prompt_blocks[1].active);
        assert_eq!(off_res.after_cbs, "Core v6");

        let (_, on_res) = &batch[1];
        assert!(on_res.prompt_blocks[1].active);
        assert_eq!(
            on_res.after_cbs,
            "Core v6\n\nThink step by step (v6)"
        );
        assert!(on_res.estimated_tokens > off_res.estimated_tokens);
    }

    #[test]
    fn evaluates_extended_cbs_context_math_string_array_and_dict_macros() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Nia".into(),
                ai_model: Some("gemini-pro".into()),
                max_context: Some(128_000),
                ..Default::default()
            },
            description: "Brave librarian".into(),
            first_message: concat!(
                "last={{lastmessage}}|char={{lastcharmessage}}|idx={{chatindex}}|",
                "desc={{chardesc}}|persona={{persona}}|model={{model}}|ctx={{maxcontext}}|",
                "math={{round::3.6}}/{{floor::3.9}}/{{ceil::3.1}}/{{abs::-7}}/{{min::9::2::5}}/{{max::9::2::5}}/{{pow::2::4}}|",
                "str={{length::안녕!}}/{{contains::hello world::world}}/{{startswith::abc::ab}}/{{endswith::abc::bc}}|",
                "arr={{settempvar::a::{{split::red,blue,green::,}}}}{{arraylength::{{gettempvar::a}}}}:{{arrayelement::{{gettempvar::a}}::-1}}:",
                "{{arrayincludes::{{arraypush::{{gettempvar::a}}::gold}}::gold}}:",
                "{{join::{{arraypop::{{gettempvar::a}}}}::-}}|",
                "dict={{settempvar::d::{{makedict::hp::10::mp::5}}}}{{dictelement::{{dictset::{{gettempvar::d}}::hp::25}}::hp}}|",
                "dice={{roll::2d6}}|rand={{randint::1::10}}|pick0={{random::alpha::beta::gamma}}"
            )
            .into(),
            ..Default::default()
        };

        let req = SimulateRequest {
            message: "Open the gate".into(),
            user_name: "Alex".into(),
            persona_prompt: Some("Night traveler".into()),
            chat_history: vec![
                SimChatMessage {
                    role: "user".into(),
                    content: "Hello".into(),
                    ..Default::default()
                },
                SimChatMessage {
                    role: "assistant".into(),
                    content: "Welcome back".into(),
                    ..Default::default()
                },
            ],
            seed: Some(42),
            ..Default::default()
        };

        let res1 = simulate_document(&doc, &req);
        let res2 = simulate_document(&doc, &req);
        assert_eq!(res1.after_cbs, res2.after_cbs);
        assert!(res1.after_cbs.contains("last=Open the gate|char=Welcome back|idx=2|"));
        assert!(res1.after_cbs.contains("desc=Brave librarian|persona=Night traveler|model=gemini-pro|ctx=128000|"));
        assert!(res1.after_cbs.contains("math=4/3/4/7/2/9/16|"));
        assert!(res1.after_cbs.contains("str=3/1/1/1|"));
        assert!(res1.after_cbs.contains("arr=3:green:1:red-blue|"));
        assert!(res1.after_cbs.contains("dict=25|"));
        assert!(res1.unexpanded_cbs.is_empty(), "unexpected: {:?}", res1.unexpanded_cbs);

        let zero_seed = simulate_document(
            &doc,
            &SimulateRequest {
                seed: Some(0),
                ..req.clone()
            },
        );
        assert!(zero_seed.after_cbs.ends_with("|pick0=alpha"));
    }

    #[test]
    fn multiturn_lorebook_supports_scan_depth_recursion_probability_and_at_depth_injection() {
        let mut excl_extra = serde_json::Map::new();
        excl_extra.insert("excludeRecursion".into(), serde_json::Value::Bool(true));

        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Nia".into(),
                ..Default::default()
            },
            description: "Library keeper".into(),
            lorebook: vec![
                LorebookItem {
                    id: "l_old".into(),
                    comment: "OldHistoryOnly".into(),
                    keys: "ancient_seal".into(),
                    insert_order: 10,
                    mode: "normal".into(),
                    position: "before_char".into(),
                    probability: 100,
                    content: "Seal info".into(),
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_root".into(),
                    comment: "Tower".into(),
                    keys: "tower".into(),
                    insert_order: 20,
                    mode: "normal".into(),
                    position: "before_char".into(),
                    probability: 100,
                    content: "Inside the tower sleeps a dragon.".into(),
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_rec".into(),
                    comment: "Dragon".into(),
                    keys: "dragon".into(),
                    insert_order: 30,
                    mode: "normal".into(),
                    position: "at_depth".into(),
                    depth: 1,
                    probability: 100,
                    content: "Dragon depth note".into(),
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_excl".into(),
                    comment: "ExcludedRec".into(),
                    keys: "dragon".into(),
                    insert_order: 40,
                    mode: "normal".into(),
                    position: "after_char".into(),
                    probability: 100,
                    content: "Should not fire recursively".into(),
                    extra: excl_extra,
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_zero".into(),
                    comment: "ZeroProb".into(),
                    keys: "tower".into(),
                    insert_order: 50,
                    mode: "normal".into(),
                    position: "before_char".into(),
                    probability: 0,
                    use_probability: Some(true),
                    content: "Never triggers".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let res = simulate_document(
            &doc,
            &SimulateRequest {
                message: "Let us enter the tower".into(),
                chat_history: vec![
                    SimChatMessage {
                        role: "user".into(),
                        content: "Mentioned ancient_seal long ago".into(),
                        ..Default::default()
                    },
                    SimChatMessage {
                        role: "assistant".into(),
                        content: "Middle turn".into(),
                        ..Default::default()
                    },
                ],
                scan_depth: Some(2),
                enable_recursion: true,
                seed: Some(7),
                ..Default::default()
            },
        );

        let names: Vec<&str> = res.active_lore.iter().map(|l| l.comment.as_str()).collect();
        assert_eq!(names, vec!["Tower", "Dragon"]);
        assert!(res.active_lore[1].reason.starts_with("recursion(1):"));

        let default_req: SimulateRequest = serde_json::from_str("{}").unwrap();
        assert!(!default_req.enable_recursion);
        assert!(!SimulateRequest::default().enable_recursion);
        let default_res = simulate_document(
            &doc,
            &SimulateRequest {
                message: "Let us enter the tower".into(),
                scan_depth: Some(2),
                seed: Some(7),
                ..Default::default()
            },
        );
        let default_names: Vec<&str> = default_res
            .active_lore
            .iter()
            .map(|l| l.comment.as_str())
            .collect();
        assert_eq!(default_names, vec!["Tower"]);

        let depth_idx = res
            .compiled_messages
            .iter()
            .position(|m| m.source == "lorebook:at_depth")
            .expect("at_depth lore must be injected into compiled_messages");
        let user_idx = res
            .compiled_messages
            .iter()
            .position(|m| m.source == "user_message")
            .expect("user_message must be present");
        assert_eq!(depth_idx + 1, user_idx);
    }

    #[test]
    fn risup_prompt_compiler_handles_inner_format_chat_ranges_and_unexpanded_cbs() {
        use crate::workspace::PromptBlockItem;
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risup,
            manifest: WorkspaceManifest {
                name: "PresetA".into(),
                ..Default::default()
            },
            description: "Main char desc".into(),
            prompts: vec![
                PromptBlockItem {
                    id: "p_sys".into(),
                    block_type: "plain".into(),
                    role: Some("system".into()),
                    name: Some("Sys".into()),
                    text: "System {{img::banner}} {{unknown_macro_xyz}}".into(),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_desc".into(),
                    block_type: "description".into(),
                    role: Some("system".into()),
                    name: Some("Desc".into()),
                    inner_format: Some("<char>{{slot}}</char>".into()),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_chat".into(),
                    block_type: "chat".into(),
                    range_start: Some(-2),
                    range_end: Some(serde_json::Value::String("end".into())),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let res = simulate_document(
            &doc,
            &SimulateRequest {
                message: "Turn 3".into(),
                chat_history: vec![
                    SimChatMessage {
                        role: "user".into(),
                        content: "Turn 1".into(),
                        ..Default::default()
                    },
                    SimChatMessage {
                        role: "assistant".into(),
                        content: "Turn 2".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        );

        assert_eq!(res.compiled_messages.len(), 4);
        assert_eq!(res.compiled_messages[1].content, "<char>Main char desc</char>");
        assert_eq!(res.compiled_messages[2].role, "assistant");
        assert_eq!(res.compiled_messages[2].content, "Turn 2");
        assert_eq!(res.compiled_messages[3].role, "user");
        assert_eq!(res.compiled_messages[3].content, "Turn 3");
        assert_eq!(res.unexpanded_cbs, vec!["{{unknown_macro_xyz}}".to_string()]);
    }

    #[test]
    fn pheme_cbs_any_null_toggles_role2_globalnote_chatml_and_examples() {
        use crate::workspace::PromptBlockItem;
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Risup,
            manifest: WorkspaceManifest {
                name: "PhemeV6".into(),
                ..Default::default()
            },
            global_note: "NOTE[{{original}}]".into(),
            example_message: "<START>\n{{user}}: Hi <bot>\n{{char}}: Hello <user>!".into(),
            toggles: concat!(
                "genre_noir=느와르=select=끄기,켜기\n",
                "genre_comedy=코미디=select=끄기,켜기\n",
                "reader_pref=독자 취향=textarea\n"
            )
            .into(),
            prompts: vec![
                PromptBlockItem {
                    id: "p_controls".into(),
                    block_type: "plain".into(),
                    role: Some("system".into()),
                    name: Some("Controls".into()),
                    text: concat!(
                        "{{#code}}{{settempvar::x::3}}{{/code}}",
                        "{{#when::keep::{{any::{{getglobalvar::toggle_genre_noir}}::{{getglobalvar::toggle_genre_comedy}}}}}}GENRE_ON{{/when}}|",
                        "all={{all::1::1}}|",
                        "unset={{getglobalvar::toggle_nonexistent}}|",
                        "pref={{#when::{{and::{{notequal::{{getglobalvar::toggle_reader_pref}}::null}}::{{greater::{{length::{{getglobalvar::toggle_reader_pref}}}}::0}}}}}}HAS_PREF{{:else}}NO_PREF{{/when}}|",
                        "math={{sum::1::2::3}}/{{average::2::4::6}}/{{fixnum::3.14159::2}}/{{remaind::10::3}}|",
                        "str={{capitalize::hello}}/{{reverse::abc}}/{{spread::{{filter::[\"a\",\"\",\"a\",\"b\"]::all}}}}|",
                        "rng={{join::{{range::1::4}}::,}}|esc={{bo}}{{gettempvar::x}}{{bc}}|{{bg::hall}}|{{inlay::card}}"
                    )
                    .into(),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_mem".into(),
                    block_type: "memory".into(),
                    role2: Some("user".into()),
                    name: Some("Memory".into()),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_gn".into(),
                    block_type: "plain".into(),
                    type2: Some("globalNote".into()),
                    role: Some("user".into()),
                    name: Some("GlobalNote".into()),
                    text: "ORIG".into(),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_an".into(),
                    block_type: "authornote".into(),
                    role2: Some("user".into()),
                    name: Some("AuthorNote".into()),
                    default_text: Some("Default AN for <bot>".into()),
                    inner_format: Some("<an>{{slot}}</an>".into()),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_cache".into(),
                    block_type: "cache".into(),
                    role: Some("all".into()),
                    name: Some("Cache".into()),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_chatml".into(),
                    block_type: "chatML".into(),
                    name: Some("ChatML".into()),
                    text: "<|im_start|>user\nPing<|im_end|>\n<|im_start|>assistant\n<Thoughts>hidden</Thoughts>Pong<|im_end|>".into(),
                    ..Default::default()
                },
                PromptBlockItem {
                    id: "p_chat".into(),
                    block_type: "chat".into(),
                    range_start: Some(-1000),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let mut toggles = BTreeMap::new();
        toggles.insert("genre_noir".into(), "1".into());
        let res = simulate_document(
            &doc,
            &SimulateRequest {
                user_name: "Alex".into(),
                message: "Ready?".into(),
                toggles,
                ..Default::default()
            },
        );

        assert!(
            res.unexpanded_cbs.is_empty(),
            "unexpected unexpanded CBS: {:?}",
            res.unexpanded_cbs
        );
        let cache_blk = res
            .prompt_blocks
            .iter()
            .find(|b| b.id == "p_cache")
            .unwrap();
        assert!(!cache_blk.active);

        let controls = &res.compiled_messages[0];
        assert!(controls.content.contains("GENRE_ON|all=1|unset=null|pref=NO_PREF|"));
        assert!(controls.content.contains("math=6/4/3.14/1|"));
        assert!(controls.content.contains("str=Hello/cba/a::b|"));
        assert!(controls.content.contains("rng=1,2,3|esc={3}|"));

        // Memory slot with empty text must NOT duplicate global_note.
        assert!(!res.compiled_messages.iter().any(|m| m.source == "Memory"));

        let gn = res
            .compiled_messages
            .iter()
            .find(|m| m.source == "GlobalNote")
            .unwrap();
        assert_eq!(gn.role, "user");
        assert_eq!(gn.content, "NOTE[ORIG]");

        let an = res
            .compiled_messages
            .iter()
            .find(|m| m.source == "AuthorNote")
            .unwrap();
        assert_eq!(an.role, "user");
        assert_eq!(an.content, "<an>Default AN for PhemeV6</an>");

        let chatml_msgs: Vec<_> = res
            .compiled_messages
            .iter()
            .filter(|m| m.source == "ChatML")
            .collect();
        assert_eq!(chatml_msgs.len(), 2);
        assert_eq!(chatml_msgs[0].role, "user");
        assert_eq!(chatml_msgs[0].content, "Ping");
        assert_eq!(chatml_msgs[1].role, "assistant");
        assert_eq!(chatml_msgs[1].content, "Pong");

        let ex_msgs: Vec<_> = res
            .compiled_messages
            .iter()
            .filter(|m| m.source == "example_message")
            .collect();
        assert_eq!(ex_msgs.len(), 3);
        assert_eq!(ex_msgs[1].content, "Hi PhemeV6");
        assert_eq!(ex_msgs[2].content, "Hello Alex!");
    }

    #[test]
    fn lorebook_at_at_decorators_and_js_regex_literal_keys() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Hinano".into(),
                ..Default::default()
            },
            lorebook: vec![
                LorebookItem {
                    id: "l_depth".into(),
                    comment: "DepthUser".into(),
                    keys: r"/\bhero\s+\d+\b/i".into(),
                    use_regex: true,
                    insert_order: 10,
                    mode: "normal".into(),
                    probability: 100,
                    content: "@@depth 0\n@@role invalid\n@@@role user\nDepth body for {{char}}".into(),
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_end".into(),
                    comment: "EndNote".into(),
                    keys: "sword".into(),
                    insert_order: 20,
                    mode: "normal".into(),
                    probability: 100,
                    content: "@@end\n@@match_full_word\n@@additional_keys shield\n@@exclude_keys cursed\nPost everything lore".into(),
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_inject".into(),
                    comment: "InjectPart".into(),
                    always_active: true,
                    insert_order: 30,
                    mode: "normal".into(),
                    probability: 100,
                    content: "@@inject_lore DepthUser\n[Injected]".into(),
                    ..Default::default()
                },
                LorebookItem {
                    id: "l_after".into(),
                    comment: "LateOnly".into(),
                    always_active: true,
                    insert_order: 40,
                    mode: "normal".into(),
                    probability: 100,
                    content: "@@activate_only_after 5\nToo early".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let res = simulate_document(
            &doc,
            &SimulateRequest {
                message: "Hero 7 drew a sword and shield.".into(),
                ..Default::default()
            },
        );

        let names: Vec<&str> = res.active_lore.iter().map(|l| l.comment.as_str()).collect();
        assert_eq!(names, vec!["DepthUser", "EndNote", "InjectPart"]);

        let depth_msg = res
            .compiled_messages
            .iter()
            .find(|m| m.source == "lorebook:at_depth")
            .expect("depth decorator message");
        assert_eq!(depth_msg.role, "user");
        assert!(!depth_msg.content.contains("@@"));
        assert_eq!(depth_msg.content, "Depth body for Hinano\n[Injected]");

        let last_msg = res.compiled_messages.last().unwrap();
        assert_eq!(last_msg.source, "lorebook:post_everything");
        assert_eq!(last_msg.content, "Post everything lore");

        // Excluding key blocks EndNote and partial word "swordsman" does not match @@match_full_word.
        let blocked = simulate_document(
            &doc,
            &SimulateRequest {
                message: "swordsman shield cursed".into(),
                ..Default::default()
            },
        );
        assert!(!blocked.active_lore.iter().any(|l| l.comment == "EndNote"));
    }

    #[test]
    fn risu_regex_order_move_local_lore_rollp_and_single_pass_risup() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Arc".into(),
                ..Default::default()
            },
            personality: "Playful vampire".into(),
            scenario: "Moonlit street".into(),
            first_message: "Body {{rollp::2d6}} == {{rollp::2d6}} [HDR:Top]".into(),
            lorebook: vec![LorebookItem {
                id: "l_slash".into(),
                comment: "SlashQuirk".into(),
                keys: "/?(?:시엘|알퀘이드)/u".into(),
                use_regex: true,
                content: "@@indicator phi\nFound heroine".into(),
                ..Default::default()
            }],
            lua_triggers: vec![LuaTriggerItem {
                id: "t1".into(),
                name: "boot".into(),
                event: "input".into(),
                content: "print('booted')\nupsertLocalLoreBook(id, 'DynamicQuest', 'Slay dragon', { alwaysActive = true }):await()\n".into(),
                ..Default::default()
            }],
            regex_scripts: vec![
                RegexItem {
                    id: "r_low".into(),
                    comment: "low_order".into(),
                    regex_type: "editinput".into(),
                    able_flag: true,
                    flag: "g<order 1>".into(),
                    in_pattern: r"\[TOP:([^\]]+)\]".into(),
                    out_pattern: "<header>$1</header>".into(),
                    ..Default::default()
                },
                RegexItem {
                    id: "r_high".into(),
                    comment: "high_order_move".into(),
                    regex_type: "editinput".into(),
                    able_flag: true,
                    flag: "g<order 10><move_top>".into(),
                    in_pattern: r"\s*\[HDR:([^\]]+)\]".into(),
                    out_pattern: "[TOP:$1]".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let res = simulate_document(
            &doc,
            &SimulateRequest {
                mode: "editinput".into(),
                message: "알퀘이드 등장".into(),
                seed: Some(42),
                ..Default::default()
            },
        );

        assert_eq!(res.lua_logs, vec!["booted"]);
        assert_eq!(
            res.applied_regex,
            vec!["high_order_move", "low_order"],
            "higher <order N> must run first"
        );
        assert!(res.after_regex.starts_with("<header>Top</header>\nBody "));
        let body_line = res.after_regex.lines().nth(1).unwrap();
        let parts: Vec<&str> = body_line
            .strip_prefix("Body ")
            .unwrap()
            .split(" == ")
            .collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], parts[1], "rollp must be deterministic per turn");

        let lore_names: Vec<&str> = res.active_lore.iter().map(|l| l.comment.as_str()).collect();
        assert!(lore_names.contains(&"SlashQuirk"));
        assert!(lore_names.contains(&"DynamicQuest"));
        assert!(res.compiled_messages.iter().any(|m| m.source == "personality"));
        assert!(res.compiled_messages.iter().any(|m| m.source == "scenario"));

        // Single-pass .risup prompt evaluation must not execute {{addvar}} or {{roll}} twice.
        let risup = WorkspaceDocument {
            kind: ArtifactKind::Risup,
            variables: "cnt=0\n".into(),
            prompts: vec![crate::workspace::PromptBlockItem {
                id: "p1".into(),
                block_type: "plain".into(),
                role: Some("system".into()),
                name: Some("Counter".into()),
                text: "{{addvar::cnt::1}}Roll={{roll::1d1000}} Cnt={{getvar::cnt}}".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let pres = simulate_document(
            &risup,
            &SimulateRequest {
                seed: Some(77),
                ..Default::default()
            },
        );
        assert_eq!(pres.resolved_variables.get("cnt").map(String::as_str), Some("1"));
        assert_eq!(pres.prompt_blocks[0].rendered_text, pres.compiled_messages[0].content);
    }
}
