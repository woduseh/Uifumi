pub(crate) mod cbs_eval;

pub use cbs_eval::eval_cbs_text;

use crate::{
    cbs::{normalize_fn, parse_cbs_cst, CbsNode},
    codec_charx::normalize_regex_type,
    lua_eval::{run_sandboxed_lua, TriggerTrace},
    workspace::{load_workspace, ArtifactKind, LorebookItem, RegexItem, WorkspaceDocument},
    Result,
};
use cbs_eval::{eval_cbs_text_with_env, eval_cbs_text_with_temp, splitmix64, CbsEnv};
use fancy_regex::RegexBuilder as FancyRegexBuilder;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Arc, OnceLock, RwLock},
};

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
    #[serde(default = "default_true")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub enable_recursion: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable, type = "number"))]
    pub seed: Option<u64>,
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
            enable_recursion: true,
            seed: None,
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

fn normalize_prompt_role(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "user" => "user",
        "assistant" | "char" | "bot" | "model" => "assistant",
        _ => "system",
    }
}

fn lore_extra_bool(lore: &LorebookItem, camel: &str, snake: &str) -> bool {
    let direct = lore
        .extra
        .get(snake)
        .or_else(|| lore.extra.get(camel))
        .and_then(|v| v.as_bool());
    if let Some(b) = direct {
        return b;
    }
    lore.extra
        .get("extensions")
        .and_then(|e| e.as_object())
        .and_then(|ext| ext.get(camel).or_else(|| ext.get(snake)))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn lore_scan_depth(lore: &LorebookItem, default_depth: usize) -> usize {
    let direct = lore
        .extra
        .get("scan_depth")
        .or_else(|| lore.extra.get("scanDepth"))
        .and_then(|v| v.as_u64());
    if let Some(d) = direct {
        return d as usize;
    }
    lore.extra
        .get("extensions")
        .and_then(|e| e.as_object())
        .and_then(|ext| ext.get("scanDepth").or_else(|| ext.get("scan_depth")))
        .and_then(|v| v.as_u64())
        .map(|d| d as usize)
        .unwrap_or(default_depth)
}

fn lore_depth_role(lore: &LorebookItem) -> &'static str {
    let raw = lore
        .extra
        .get("role")
        .or_else(|| {
            lore.extra
                .get("extensions")
                .and_then(|e| e.as_object())
                .and_then(|ext| ext.get("role"))
        });
    match raw {
        Some(serde_json::Value::String(s)) => normalize_prompt_role(s),
        Some(serde_json::Value::Number(n)) => match n.as_i64() {
            Some(1) => "user",
            Some(2) => "assistant",
            _ => "system",
        },
        _ => "system",
    }
}

fn lore_passes_probability(lore: &LorebookItem, seed: u64) -> bool {
    if lore.use_probability == Some(false) || lore.probability >= 100 {
        return true;
    }
    if lore.probability <= 0 {
        return lore.use_probability != Some(true);
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ seed;
    for part in [&lore.id, &lore.file_path, &lore.comment, &lore.keys] {
        for &b in part.as_bytes() {
            hash ^= b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let roll = (splitmix64(hash) % 100) as i64;
    roll < lore.probability
}

fn match_lore_entry(lore: &LorebookItem, hay: &str, lower_hay: &str) -> Option<String> {
    if lore.always_active || lore.mode == "constant" {
        return Some("alwaysActive".to_string());
    }
    let primary = match_lore_keys(hay, lower_hay, &lore.keys, lore.use_regex)?;
    if lore.selective && !lore.secondary_keys.trim().is_empty() {
        let logic = lore.selective_logic.unwrap_or(0);
        match_secondary_lore_keys(
            hay,
            lower_hay,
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
}

fn push_compiled_msg(
    out: &mut Vec<CompiledPromptMessage>,
    role: &str,
    source: impl Into<String>,
    content: String,
) {
    if content.trim().is_empty() {
        return;
    }
    let tok = estimate_tokens(&content);
    out.push(CompiledPromptMessage {
        role: normalize_prompt_role(role).to_string(),
        content,
        source: source.into(),
        estimated_tokens: tok,
    });
}

fn slice_chat_range(
    turns: &[CompiledPromptMessage],
    range_start: Option<i64>,
    range_end: Option<&serde_json::Value>,
) -> Vec<CompiledPromptMessage> {
    let len = turns.len() as isize;
    let start = match range_start {
        Some(n) if n < 0 => (len + n as isize).max(0) as usize,
        Some(n) => (n as usize).min(turns.len()),
        None => 0,
    };
    let end = match range_end {
        Some(serde_json::Value::String(s)) if s.eq_ignore_ascii_case("end") => turns.len(),
        Some(serde_json::Value::Number(num)) => {
            let n = num.as_i64().unwrap_or(len as i64);
            if n < 0 {
                (len + n as isize).max(0) as usize
            } else {
                (n as usize).min(turns.len())
            }
        }
        _ => turns.len(),
    };
    if start < end {
        turns[start..end].to_vec()
    } else {
        Vec::new()
    }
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
                    "raw" | "img" | "image" | "video" | "audio" | "bgm" | "emotion" | "asset"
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
    let mut vars = parse_default_vars(&doc.variables);
    for (k, v) in &req.variables {
        vars.insert(k.clone(), v.clone());
    }
    let mut temp_vars = BTreeMap::new();

    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in &req.toggles {
        toggles.insert(k.clone(), v.clone());
    }

    let persona = req.persona_prompt.as_deref().unwrap_or("");
    let ai_model = doc.manifest.ai_model.as_deref().unwrap_or("");
    let max_context = doc.manifest.max_context.unwrap_or(0);
    let seed = req.seed.unwrap_or(0);
    let mut call_counter = 0u64;

    macro_rules! eval_cbs {
        ($src:expr, $vars_ref:expr, $temp_ref:expr, $slot:expr) => {
            eval_cbs_text_with_env(
                $src,
                CbsEnv {
                    char_name: &doc.manifest.name,
                    user_name: &req.user_name,
                    char_desc: &doc.description,
                    persona,
                    ai_model,
                    max_context,
                    chat_history: &req.chat_history,
                    current_message: &req.message,
                    default_slot: $slot,
                    seed,
                    call_counter: &mut call_counter,
                },
                $vars_ref,
                $temp_ref,
                &toggles,
            )
        };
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
    let mut rendered_lore_entries: Vec<(&LorebookItem, String)> = Vec::new();
    let lore_sorted: Vec<&LorebookItem> = {
        let mut v: Vec<&LorebookItem> = doc
            .lorebook
            .iter()
            .filter(|l| l.mode != "folder" && l.enabled != Some(false))
            .collect();
        v.sort_by_key(|l| l.insert_order);
        v
    };

    let mut scan_msgs: Vec<&str> = req
        .chat_history
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    if !req.message.is_empty() {
        scan_msgs.push(req.message.as_str());
    }
    let default_scan_depth = req.scan_depth.unwrap_or(10);
    let mut activated_indices: HashSet<usize> = HashSet::new();
    let mut frontier_texts: Vec<String> = Vec::new();

    for (idx, lore) in lore_sorted.iter().enumerate() {
        let entry_depth = lore_scan_depth(lore, default_scan_depth);
        let hay = if lore.always_active || lore.mode == "constant" {
            String::new()
        } else if entry_depth == 0 || scan_msgs.is_empty() {
            req.message.clone()
        } else {
            let start = scan_msgs.len().saturating_sub(entry_depth);
            scan_msgs[start..].join("\n")
        };
        let lower_hay = hay.to_lowercase();

        if let Some(reason) = match_lore_entry(lore, &hay, &lower_hay) {
            if !lore_passes_probability(lore, seed) {
                continue;
            }
            activated_indices.insert(idx);
            let evaluated = eval_cbs!(&lore.content, &mut vars, &mut temp_vars, "");
            if !lore_extra_bool(lore, "preventRecursion", "prevent_recursion") {
                frontier_texts.push(evaluated.clone());
            }
            active_lore.push(ActivatedLore {
                comment: lore.comment.clone(),
                file_path: lore.file_path.clone(),
                insert_order: lore.insert_order,
                reason,
                estimated_tokens: estimate_tokens(&evaluated),
            });
            rendered_lore_entries.push((lore, evaluated));
        }
    }

    if req.enable_recursion {
        for round in 1..=4usize {
            if frontier_texts.is_empty() {
                break;
            }
            let rec_hay = frontier_texts.join("\n");
            let rec_lower = rec_hay.to_lowercase();
            let mut next_frontier = Vec::new();

            for (idx, lore) in lore_sorted.iter().enumerate() {
                if activated_indices.contains(&idx)
                    || lore_extra_bool(lore, "excludeRecursion", "exclude_recursion")
                {
                    continue;
                }
                if let Some(reason) = match_lore_entry(lore, &rec_hay, &rec_lower) {
                    if !lore_passes_probability(lore, seed) {
                        continue;
                    }
                    activated_indices.insert(idx);
                    let evaluated = eval_cbs!(&lore.content, &mut vars, &mut temp_vars, "");
                    if !lore_extra_bool(lore, "preventRecursion", "prevent_recursion") {
                        next_frontier.push(evaluated.clone());
                    }
                    active_lore.push(ActivatedLore {
                        comment: lore.comment.clone(),
                        file_path: lore.file_path.clone(),
                        insert_order: lore.insert_order,
                        reason: format!("recursion({round}):{reason}"),
                        estimated_tokens: estimate_tokens(&evaluated),
                    });
                    rendered_lore_entries.push((lore, evaluated));
                }
            }
            frontier_texts = next_frontier;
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
                let rendered = eval_cbs!(src, &mut vars, &mut temp_vars, "");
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
        eval_cbs!(&after_lua, &mut vars, &mut temp_vars, "")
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
        eval_cbs!(&current, &mut vars, &mut temp_vars, "")
    } else {
        current
    };

    let mut before_char_lore = Vec::new();
    let mut after_char_lore = Vec::new();
    let mut depth_lore: Vec<(usize, &'static str, String)> = Vec::new();
    for (lore, text) in &rendered_lore_entries {
        if text.trim().is_empty() {
            continue;
        }
        match lore.position.as_str() {
            "after_char" => after_char_lore.push(text.clone()),
            "at_depth" => depth_lore.push((
                lore.depth.max(0) as usize,
                lore_depth_role(lore),
                text.clone(),
            )),
            _ => before_char_lore.push(text.clone()),
        }
    }

    let mut compile_vars = vars.clone();
    let mut compile_temp = temp_vars.clone();

    let mut base_turns: Vec<CompiledPromptMessage> = Vec::new();
    for msg in &req.chat_history {
        push_compiled_msg(&mut base_turns, &msg.role, "chat_history", msg.content.clone());
    }
    if !req.message.is_empty() {
        push_compiled_msg(&mut base_turns, "user", "user_message", req.message.clone());
    } else if base_turns.is_empty() && doc.kind != ArtifactKind::Risup && !doc.first_message.is_empty() {
        let fm = eval_cbs!(&doc.first_message, &mut compile_vars, &mut compile_temp, "");
        push_compiled_msg(&mut base_turns, "assistant", "first_message", fm);
    }

    let mut depth_buckets: BTreeMap<usize, Vec<(&'static str, String)>> = BTreeMap::new();
    for (d, role, text) in &depth_lore {
        let pos = base_turns.len().saturating_sub(*d);
        depth_buckets
            .entry(pos)
            .or_default()
            .push((*role, text.clone()));
    }
    let mut conversation_turns: Vec<CompiledPromptMessage> =
        Vec::with_capacity(base_turns.len() + depth_lore.len());
    for idx in 0..=base_turns.len() {
        if let Some(injected) = depth_buckets.get(&idx) {
            for (role, text) in injected {
                push_compiled_msg(&mut conversation_turns, role, "lorebook:at_depth", text.clone());
            }
        }
        if let Some(turn) = base_turns.get(idx) {
            conversation_turns.push(turn.clone());
        }
    }

    let mut compiled_messages: Vec<CompiledPromptMessage> = Vec::new();
    let eval_desc = eval_cbs!(&doc.description, &mut compile_vars, &mut compile_temp, "");
    let eval_global_note = eval_cbs!(&doc.global_note, &mut compile_vars, &mut compile_temp, "");
    let eval_persona = eval_cbs!(persona, &mut compile_vars, &mut compile_temp, "");
    let eval_author_note = eval_cbs!(
        req.author_note.as_deref().unwrap_or(""),
        &mut compile_vars,
        &mut compile_temp,
        ""
    );
    let all_non_depth_lore = before_char_lore
        .iter()
        .chain(after_char_lore.iter())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n\n");

    if doc.kind == ArtifactKind::Risup && !doc.prompts.is_empty() {
        let pid = req.prompt_id.as_deref().unwrap_or("");
        for p in doc
            .prompts
            .iter()
            .filter(|p| matches_prompt_filter(p, pid))
        {
            let btype = p.block_type.to_ascii_lowercase();
            let role = p.role.as_deref().unwrap_or("system");
            let source = p
                .name
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(if !p.id.is_empty() {
                    p.id.as_str()
                } else {
                    p.block_type.as_str()
                });
            macro_rules! wrap_slot {
                ($slot_val:expr) => {{
                    let sv: &str = $slot_val;
                    if sv.trim().is_empty() {
                        String::new()
                    } else if let Some(fmt) =
                        p.inner_format.as_deref().filter(|s| !s.trim().is_empty())
                    {
                        eval_cbs!(fmt, &mut compile_vars, &mut compile_temp, sv)
                    } else {
                        sv.to_string()
                    }
                }};
            }
            match btype.as_str() {
                "chat" => {
                    for m in slice_chat_range(
                        &conversation_turns,
                        p.range_start,
                        p.range_end.as_ref(),
                    ) {
                        compiled_messages.push(m);
                    }
                }
                "description" => {
                    let text = wrap_slot!(&eval_desc);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                "persona" => {
                    let text = wrap_slot!(&eval_persona);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                "lorebook" => {
                    let text = wrap_slot!(&all_non_depth_lore);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                "authornote" => {
                    let text = wrap_slot!(&eval_author_note);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                "memory" | "posteverything" | "globalnote" => {
                    let base = if !p.text.is_empty() {
                        eval_cbs!(&p.text, &mut compile_vars, &mut compile_temp, "")
                    } else {
                        eval_global_note.clone()
                    };
                    let text = wrap_slot!(&base);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                _ => {
                    if !p.text.is_empty() {
                        let rendered =
                            eval_cbs!(&p.text, &mut compile_vars, &mut compile_temp, "");
                        push_compiled_msg(&mut compiled_messages, role, source, rendered);
                    }
                }
            }
        }
    } else if doc.kind == ArtifactKind::Risup && !doc.manifest.formatting_order.is_empty() {
        let eval_jb = eval_cbs!(&doc.first_message, &mut compile_vars, &mut compile_temp, "");
        for slot in &doc.manifest.formatting_order {
            let Some(name) = slot.as_str() else {
                continue;
            };
            match name {
                "main" => push_compiled_msg(&mut compiled_messages, "system", "main", eval_desc.clone()),
                "description" => {
                    push_compiled_msg(&mut compiled_messages, "system", "description", eval_desc.clone());
                }
                "personaPrompt" => {
                    push_compiled_msg(&mut compiled_messages, "system", "persona", eval_persona.clone());
                }
                "lorebook" => {
                    push_compiled_msg(
                        &mut compiled_messages,
                        "system",
                        "lorebook",
                        all_non_depth_lore.clone(),
                    );
                }
                "chats" => {
                    if conversation_turns.len() > 1 {
                        compiled_messages
                            .extend(conversation_turns[..conversation_turns.len() - 1].iter().cloned());
                    }
                }
                "lastChat" => {
                    if let Some(last) = conversation_turns.last() {
                        compiled_messages.push(last.clone());
                    }
                }
                "jailbreak" => {
                    push_compiled_msg(&mut compiled_messages, "system", "jailbreak", eval_jb.clone());
                }
                "globalNote" => {
                    push_compiled_msg(
                        &mut compiled_messages,
                        "system",
                        "global_note",
                        eval_global_note.clone(),
                    );
                }
                "authorNote" => {
                    push_compiled_msg(
                        &mut compiled_messages,
                        "system",
                        "author_note",
                        eval_author_note.clone(),
                    );
                }
                _ => {}
            }
        }
    } else {
        if !before_char_lore.is_empty() {
            push_compiled_msg(
                &mut compiled_messages,
                "system",
                "lorebook:before_char",
                before_char_lore.join("\n\n"),
            );
        }
        push_compiled_msg(&mut compiled_messages, "system", "description", eval_desc);
        push_compiled_msg(&mut compiled_messages, "system", "persona", eval_persona);
        if !after_char_lore.is_empty() {
            push_compiled_msg(
                &mut compiled_messages,
                "system",
                "lorebook:after_char",
                after_char_lore.join("\n\n"),
            );
        }
        push_compiled_msg(&mut compiled_messages, "system", "global_note", eval_global_note);
        compiled_messages.extend(conversation_turns);
        push_compiled_msg(&mut compiled_messages, "system", "author_note", eval_author_note);
        if doc.kind == ArtifactKind::Risup && !doc.first_message.is_empty() {
            let eval_jb = eval_cbs!(&doc.first_message, &mut compile_vars, &mut compile_temp, "");
            push_compiled_msg(&mut compiled_messages, "system", "jailbreak", eval_jb);
        }
    }

    let unexpanded_cbs = collect_unexpanded_cbs(&after_regex, &compiled_messages);

    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&after_regex) + lore_tokens;

    SimulateResult {
        active_lore,
        prompt_blocks,
        compiled_messages,
        unexpanded_cbs,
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
            user_name: "Jaeyeon".into(),
            persona_prompt: Some("Night traveler".into()),
            chat_history: vec![
                SimChatMessage {
                    role: "user".into(),
                    content: "Hello".into(),
                },
                SimChatMessage {
                    role: "assistant".into(),
                    content: "Welcome back".into(),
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
                    },
                    SimChatMessage {
                        role: "assistant".into(),
                        content: "Middle turn".into(),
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
                    },
                    SimChatMessage {
                        role: "assistant".into(),
                        content: "Turn 2".into(),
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
}
