pub(crate) mod cbs_eval;

pub use cbs_eval::eval_cbs_text;

use crate::{
    codec_charx::normalize_regex_type,
    lua_eval::{run_sandboxed_lua, TriggerTrace},
    workspace::{load_workspace, ArtifactKind, LorebookItem, RegexItem, WorkspaceDocument},
    Result,
};
use cbs_eval::eval_cbs_text_with_temp;
use fancy_regex::RegexBuilder as FancyRegexBuilder;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};

fn default_true() -> bool {
    true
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SimulateResult {
    pub active_lore: Vec<ActivatedLore>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub prompt_blocks: Vec<SimulatedPromptBlock>,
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

pub(crate) fn parse_default_vars(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            if !key.is_empty() {
                map.insert(key.to_string(), v.trim().to_string());
            }
        }
    }
    map
}

pub(crate) fn parse_default_toggles(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('=') {
            continue;
        }
        if let Some((k, rest)) = trimmed.split_once('=') {
            let key = k.trim();
            if key.is_empty() {
                continue;
            }
            let default_val = if rest.ends_with("=text") || rest.ends_with("=textarea") {
                String::new()
            } else {
                "0".to_string()
            };
            map.insert(key.to_string(), default_val);
        }
    }
    map
}

const REGEX_CACHE_MAX_ENTRIES: usize = 512;

pub(crate) enum CompiledRegex {
    Fast(regex::Regex),
    Fancy(fancy_regex::Regex),
}

impl CompiledRegex {
    pub(crate) fn is_match(&self, text: &str) -> bool {
        match self {
            CompiledRegex::Fast(re) => re.is_match(text),
            CompiledRegex::Fancy(re) => re.is_match(text).unwrap_or(false),
        }
    }

    pub(crate) fn replace_js_style(&self, text: &str, replacement: &str, global: bool) -> String {
        match self {
            CompiledRegex::Fast(re) => replace_js_style_fast(re, text, replacement, global),
            CompiledRegex::Fancy(re) => replace_js_style(re, text, replacement, global),
        }
    }
}

fn canonical_compile_flags(flag: &str) -> String {
    let mut prefix = String::with_capacity(3);
    if flag.contains('i') {
        prefix.push('i');
    }
    if flag.contains('m') {
        prefix.push('m');
    }
    if flag.contains('s') {
        prefix.push('s');
    }
    prefix
}

type RegexCacheMap = HashMap<(String, String), Arc<CompiledRegex>>;

pub(crate) fn compile_cached_regex(
    pattern: &str,
    flag: &str,
) -> std::result::Result<Arc<CompiledRegex>, String> {
    static CACHE: OnceLock<RwLock<RegexCacheMap>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    let prefix = canonical_compile_flags(flag);
    let key = (pattern.to_string(), prefix.clone());

    if let Ok(guard) = cache.read() {
        if let Some(hit) = guard.get(&key) {
            return Ok(Arc::clone(hit));
        }
    }

    let full = if prefix.is_empty() {
        pattern.to_string()
    } else {
        format!("(?{prefix}){pattern}")
    };

    let compiled = match regex::Regex::new(&full) {
        Ok(fast) => Arc::new(CompiledRegex::Fast(fast)),
        Err(_) => {
            let fancy = FancyRegexBuilder::new(&full)
                .backtrack_limit(250_000)
                .build()
                .map_err(|e| e.to_string())?;
            Arc::new(CompiledRegex::Fancy(fancy))
        }
    };

    if let Ok(mut guard) = cache.write() {
        if guard.len() >= REGEX_CACHE_MAX_ENTRIES {
            let drop_count = guard.len() / 2;
            let keys: Vec<(String, String)> = guard.keys().take(drop_count).cloned().collect();
            for k in keys {
                guard.remove(&k);
            }
        }
        guard.insert(key, Arc::clone(&compiled));
    }

    Ok(compiled)
}

#[allow(dead_code)]
pub(crate) fn compile_fancy_regex(
    pattern: &str,
    flag: &str,
) -> std::result::Result<fancy_regex::Regex, String> {
    let prefix = canonical_compile_flags(flag);
    let full = if prefix.is_empty() {
        pattern.to_string()
    } else {
        format!("(?{prefix}){pattern}")
    };
    FancyRegexBuilder::new(&full)
        .backtrack_limit(250_000)
        .build()
        .map_err(|e| e.to_string())
}

fn match_lore_keys(
    haystack: &str,
    lower_haystack: &str,
    keys: &str,
    use_regex: bool,
) -> Option<String> {
    let trimmed = keys.trim();
    if trimmed.is_empty() {
        return None;
    }
    if use_regex {
        if let Ok(re) = compile_cached_regex(trimmed, "i") {
            if re.is_match(haystack) {
                return Some(format!("regex:{trimmed}"));
            }
        }
        return None;
    }
    for token in trimmed
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        if lower_haystack.contains(&token.to_lowercase()) {
            return Some(format!("key:{token}"));
        }
    }
    None
}

// RisuAI / CCv3 selectiveLogic codes:
// 0 = AND ANY, 1 = NOT ALL, 2 = NOT ANY, 3 = AND ALL.
fn match_secondary_lore_keys(
    haystack: &str,
    lower_haystack: &str,
    secondary_keys: &str,
    use_regex: bool,
    selective_logic: i64,
) -> Option<String> {
    let trimmed = secondary_keys.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }

    if use_regex {
        let matched = compile_cached_regex(trimmed, "i")
            .ok()
            .map(|re| re.is_match(haystack))
            .unwrap_or(false);
        return match selective_logic {
            1 | 2 => (!matched).then(|| format!("not-regex:{trimmed}")),
            _ => matched.then(|| format!("regex:{trimmed}")),
        };
    }

    let tokens: Vec<&str> = trimmed
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Some(String::new());
    }

    let matched_tokens: Vec<&str> = tokens
        .iter()
        .copied()
        .filter(|tok| lower_haystack.contains(&tok.to_lowercase()))
        .collect();

    match selective_logic {
        1 => (matched_tokens.len() < tokens.len()).then(|| format!("not-all:{trimmed}")),
        2 => matched_tokens
            .is_empty()
            .then(|| format!("not-any:{trimmed}")),
        3 => (matched_tokens.len() == tokens.len()).then(|| format!("all:{trimmed}")),
        _ => matched_tokens
            .first()
            .map(|first| format!("key:{first}")),
    }
}

trait CapturesAccess<'t> {
    fn group_count(&self) -> usize;
    fn group_span(&self, idx: usize) -> Option<(usize, usize)>;
    fn group_str(&self, idx: usize) -> Option<&'t str>;
    fn named_str(&self, name: &str) -> Option<&'t str>;
}

impl<'t> CapturesAccess<'t> for fancy_regex::Captures<'t> {
    fn group_count(&self) -> usize {
        self.len()
    }
    fn group_span(&self, idx: usize) -> Option<(usize, usize)> {
        self.get(idx).map(|m| (m.start(), m.end()))
    }
    fn group_str(&self, idx: usize) -> Option<&'t str> {
        self.get(idx).map(|m| m.as_str())
    }
    fn named_str(&self, name: &str) -> Option<&'t str> {
        self.name(name).map(|m| m.as_str())
    }
}

impl<'t> CapturesAccess<'t> for regex::Captures<'t> {
    fn group_count(&self) -> usize {
        self.len()
    }
    fn group_span(&self, idx: usize) -> Option<(usize, usize)> {
        self.get(idx).map(|m| (m.start(), m.end()))
    }
    fn group_str(&self, idx: usize) -> Option<&'t str> {
        self.get(idx).map(|m| m.as_str())
    }
    fn named_str(&self, name: &str) -> Option<&'t str> {
        self.name(name).map(|m| m.as_str())
    }
}

fn expand_js_replacement<'t, C: CapturesAccess<'t>>(
    template: &str,
    full_text: &str,
    caps: &C,
) -> String {
    let mut out = String::with_capacity(template.len());
    let bytes = template.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'$' && i + 1 < len {
            let next = bytes[i + 1];
            match next {
                b'$' => {
                    out.push('$');
                    i += 2;
                    continue;
                }
                b'&' => {
                    if let Some(s) = caps.group_str(0) {
                        out.push_str(s);
                    }
                    i += 2;
                    continue;
                }
                b'`' => {
                    if let Some((start, _)) = caps.group_span(0) {
                        out.push_str(&full_text[..start]);
                    }
                    i += 2;
                    continue;
                }
                b'\'' => {
                    if let Some((_, end)) = caps.group_span(0) {
                        out.push_str(&full_text[end..]);
                    }
                    i += 2;
                    continue;
                }
                b'<' => {
                    if let Some(end) = template[i + 2..].find('>') {
                        let name = &template[i + 2..i + 2 + end];
                        if let Some(s) = caps.named_str(name) {
                            out.push_str(s);
                        }
                        i = i + 2 + end + 1;
                        continue;
                    }
                }
                b'0' => {
                    if i + 2 < len && bytes[i + 2].is_ascii_digit() {
                        let two = (bytes[i + 2] - b'0') as usize;
                        if two >= 1 && two < caps.group_count() {
                            if let Some(s) = caps.group_str(two) {
                                out.push_str(s);
                            }
                            i += 3;
                            continue;
                        }
                    }
                }
                b'1'..=b'9' => {
                    let mut idx_val = (next - b'0') as usize;
                    let mut consumed = 2usize;
                    if i + 2 < len && bytes[i + 2].is_ascii_digit() {
                        let two = idx_val * 10 + (bytes[i + 2] - b'0') as usize;
                        if two < caps.group_count() {
                            idx_val = two;
                            consumed = 3;
                        }
                    }
                    if idx_val < caps.group_count() {
                        if let Some(s) = caps.group_str(idx_val) {
                            out.push_str(s);
                        }
                        i += consumed;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch = template[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn replace_js_style_fast(
    re: &regex::Regex,
    text: &str,
    replacement: &str,
    global: bool,
) -> String {
    if !global {
        let Some(caps) = re.captures(text) else {
            return text.to_string();
        };
        let Some(m) = caps.get(0) else {
            return text.to_string();
        };
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..m.start()]);
        out.push_str(&expand_js_replacement(replacement, text, &caps));
        out.push_str(&text[m.end()..]);
        return out;
    }

    let mut iter = re.captures_iter(text).peekable();
    if iter.peek().is_none() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut last_end = 0usize;
    for caps in iter {
        let Some(m) = caps.get(0) else {
            continue;
        };
        out.push_str(&text[last_end..m.start()]);
        out.push_str(&expand_js_replacement(replacement, text, &caps));
        last_end = m.end();
    }
    out.push_str(&text[last_end..]);
    out
}

pub fn replace_js_style(
    re: &fancy_regex::Regex,
    text: &str,
    replacement: &str,
    global: bool,
) -> String {
    if !global {
        let Ok(Some(caps)) = re.captures(text) else {
            return text.to_string();
        };
        let Some(m) = caps.get(0) else {
            return text.to_string();
        };
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..m.start()]);
        out.push_str(&expand_js_replacement(replacement, text, &caps));
        out.push_str(&text[m.end()..]);
        return out;
    }

    let mut out = String::with_capacity(text.len());
    let mut last_end = 0usize;
    for cap_res in re.captures_iter(text) {
        let Ok(caps) = cap_res else {
            break;
        };
        let Some(m) = caps.get(0) else {
            continue;
        };
        out.push_str(&text[last_end..m.start()]);
        out.push_str(&expand_js_replacement(replacement, text, &caps));
        last_end = m.end();
    }
    out.push_str(&text[last_end..]);
    out
}

pub fn replace_all_js_style(re: &fancy_regex::Regex, text: &str, replacement: &str) -> String {
    replace_js_style(re, text, replacement, true)
}

pub fn simulate_single_regex(
    doc: &WorkspaceDocument,
    rule: &RegexItem,
    sample_text: &str,
    user_name: &str,
    var_overrides: &BTreeMap<String, String>,
    toggle_overrides: &BTreeMap<String, String>,
) -> std::result::Result<String, String> {
    let mut vars = parse_default_vars(&doc.variables);
    for (k, v) in var_overrides {
        vars.insert(k.clone(), v.clone());
    }
    let mut temp_vars = BTreeMap::new();
    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in toggle_overrides {
        toggles.insert(k.clone(), v.clone());
    }

    let first_pass = eval_cbs_text_with_temp(
        sample_text,
        &doc.manifest.name,
        user_name,
        &mut vars,
        &mut temp_vars,
        &toggles,
    );
    if rule.in_pattern.is_empty() {
        return Ok(first_pass);
    }
    let (effective_flag, is_global) = if rule.able_flag {
        (rule.flag.as_str(), rule.flag.contains('g'))
    } else {
        ("g", true)
    };
    let re = compile_cached_regex(&rule.in_pattern, effective_flag)
        .map_err(|e| format!("정규식 오류: {e}"))?;
    let replaced = re.replace_js_style(&first_pass, &rule.out_pattern, is_global);
    Ok(eval_cbs_text_with_temp(
        &replaced,
        &doc.manifest.name,
        user_name,
        &mut vars,
        &mut temp_vars,
        &toggles,
    ))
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

fn matches_prompt_filter(block: &crate::workspace::PromptBlockItem, filter: &str) -> bool {
    let f = filter.trim();
    if f.is_empty() {
        return true;
    }
    block.id == f
        || block.file_path == f
        || block.file_path.ends_with(f)
        || block.name.as_deref() == Some(f)
}

pub fn simulate_document(doc: &WorkspaceDocument, req: &SimulateRequest) -> SimulateResult {
    let mut vars = parse_default_vars(&doc.variables);
    for (k, v) in &req.variables {
        vars.insert(k.clone(), v.clone());
    }
    let mut temp_vars = BTreeMap::new();

    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in &req.toggles {
        toggles.insert(k.clone(), v.clone());
    }

    let use_risup_prompts = doc.kind == ArtifactKind::Risup
        && req.input_text.is_none()
        && !doc.prompts.is_empty();

    let before_text = if let Some(ref explicit) = req.input_text {
        explicit.clone()
    } else if use_risup_prompts {
        let pid = req.prompt_id.as_deref().unwrap_or("");
        doc.prompts
            .iter()
            .filter(|p| matches_prompt_filter(p, pid))
            .filter_map(|p| {
                if !p.text.is_empty() {
                    Some(p.text.as_str())
                } else {
                    p.inner_format.as_deref().filter(|s| !s.is_empty())
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    } else if doc.kind == ArtifactKind::Risup {
        [
            doc.description.as_str(),
            doc.global_note.as_str(),
            doc.first_message.as_str(),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
    } else if !doc.first_message.is_empty() {
        doc.first_message.clone()
    } else if doc.kind == ArtifactKind::Risum
        && req.message.is_empty()
        && !doc.background_html.is_empty()
    {
        doc.background_html.clone()
    } else {
        req.message.clone()
    };

    let (after_lua, lua_logs, trigger_traces, lua_error) =
        if req.run_lua && (!doc.lua_triggers.is_empty() || !doc.trigger_scripts.is_empty()) {
            let ev = req.lua_event.as_deref().unwrap_or(&req.mode);
            let lua_out = run_sandboxed_lua(
                doc,
                ev,
                &req.message,
                &before_text,
                &req.user_name,
                vars,
                &toggles,
            );
            vars = lua_out.vars;
            (lua_out.text, lua_out.logs, lua_out.traces, lua_out.error)
        } else {
            (before_text.clone(), Vec::new(), Vec::new(), None)
        };

    let mut active_lore: Vec<ActivatedLore> = Vec::new();
    let lore_sorted: Vec<&LorebookItem> = {
        let mut v: Vec<&LorebookItem> = doc
            .lorebook
            .iter()
            .filter(|l| l.mode != "folder" && l.enabled != Some(false))
            .collect();
        v.sort_by_key(|l| l.insert_order);
        v
    };

    let lower_message = req.message.to_lowercase();
    for lore in lore_sorted {
        let reason = if lore.always_active || lore.mode == "constant" {
            Some("alwaysActive".to_string())
        } else if let Some(primary) =
            match_lore_keys(&req.message, &lower_message, &lore.keys, lore.use_regex)
        {
            if lore.selective && !lore.secondary_keys.trim().is_empty() {
                let logic = lore.selective_logic.unwrap_or(0);
                match_secondary_lore_keys(
                    &req.message,
                    &lower_message,
                    &lore.secondary_keys,
                    lore.use_regex,
                    logic,
                )
                .map(|sec| {
                    if sec.is_empty() {
                        primary
                    } else {
                        format!("{primary} + {sec}")
                    }
                })
            } else {
                Some(primary)
            }
        } else {
            None
        };

        if let Some(reason) = reason {
            let evaluated = eval_cbs_text_with_temp(
                &lore.content,
                &doc.manifest.name,
                &req.user_name,
                &mut vars,
                &mut temp_vars,
                &toggles,
            );
            active_lore.push(ActivatedLore {
                comment: lore.comment.clone(),
                file_path: lore.file_path.clone(),
                insert_order: lore.insert_order,
                reason,
                estimated_tokens: estimate_tokens(&evaluated),
            });
        }
    }

    let mut prompt_blocks = Vec::new();
    let after_cbs = if use_risup_prompts && after_lua == before_text {
        let pid = req.prompt_id.as_deref().unwrap_or("");
        let mut rendered_chunks = Vec::new();
        for p in doc
            .prompts
            .iter()
            .filter(|p| matches_prompt_filter(p, pid))
        {
            let raw_src = if !p.text.is_empty() {
                Some(p.text.as_str())
            } else {
                p.inner_format.as_deref().filter(|s| !s.is_empty())
            };
            if let Some(src) = raw_src {
                let rendered = eval_cbs_text_with_temp(
                    src,
                    &doc.manifest.name,
                    &req.user_name,
                    &mut vars,
                    &mut temp_vars,
                    &toggles,
                );
                let active = !rendered.trim().is_empty();
                let tok = if active {
                    estimate_tokens(&rendered)
                } else {
                    0
                };
                if active {
                    rendered_chunks.push(rendered.clone());
                }
                prompt_blocks.push(SimulatedPromptBlock {
                    id: p.id.clone(),
                    file_path: p.file_path.clone(),
                    block_type: p.block_type.clone(),
                    role: p.role.clone(),
                    name: p.name.clone(),
                    active,
                    rendered_text: rendered,
                    estimated_tokens: tok,
                });
            } else {
                prompt_blocks.push(SimulatedPromptBlock {
                    id: p.id.clone(),
                    file_path: p.file_path.clone(),
                    block_type: p.block_type.clone(),
                    role: p.role.clone(),
                    name: p.name.clone(),
                    active: true,
                    rendered_text: String::new(),
                    estimated_tokens: 0,
                });
            }
        }
        rendered_chunks.join("\n\n")
    } else {
        eval_cbs_text_with_temp(
            &after_lua,
            &doc.manifest.name,
            &req.user_name,
            &mut vars,
            &mut temp_vars,
            &toggles,
        )
    };

    let mut current = after_cbs.clone();
    let mut applied_regex = Vec::new();
    let target_mode = normalize_regex_type(&req.mode);

    for rule in &doc.regex_scripts {
        let rtype = normalize_regex_type(&rule.regex_type);
        if rtype == "disabled" || rtype != target_mode || rule.in_pattern.is_empty() {
            continue;
        }
        let (eff_flag, is_global) = if rule.able_flag {
            (rule.flag.as_str(), rule.flag.contains('g'))
        } else {
            ("g", true)
        };
        if let Ok(re) = compile_cached_regex(&rule.in_pattern, eff_flag) {
            let replaced = re.replace_js_style(&current, &rule.out_pattern, is_global);
            if replaced != current {
                applied_regex.push(if rule.comment.is_empty() {
                    rule.in_pattern.clone()
                } else {
                    rule.comment.clone()
                });
                current = replaced;
            }
        }
    }

    let after_regex = if !applied_regex.is_empty() && current.contains("{{") {
        eval_cbs_text_with_temp(
            &current,
            &doc.manifest.name,
            &req.user_name,
            &mut vars,
            &mut temp_vars,
            &toggles,
        )
    } else {
        current
    };

    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&after_regex) + lore_tokens;

    SimulateResult {
        active_lore,
        prompt_blocks,
        before_text,
        after_lua,
        after_cbs,
        after_regex,
        applied_regex,
        lua_logs,
        lua_error,
        trigger_traces,
        resolved_variables: vars,
        estimated_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{ArtifactKind, LuaTriggerItem, RegexItem, WorkspaceManifest};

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
}
