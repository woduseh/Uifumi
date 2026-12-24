pub(crate) mod cbs_eval;
pub(crate) mod lore_decorators;

pub use cbs_eval::eval_cbs_text;
pub(crate) use lore_decorators::{parse_lore_decorators, LoreDecorators, ParsedLoreDecorators};

use crate::{
    cbs::{normalize_fn, parse_cbs_cst, CbsNode},
    codec_charx::normalize_regex_type,
    lua_eval::{run_lua_turn, LuaTurn, TriggerTrace},
    workspace::{load_workspace, ArtifactKind, LorebookItem, RegexItem, WorkspaceDocument},
    Result,
};
use cbs_eval::{eval_cbs_text_with_env, splitmix64, CbsEnv};
use fancy_regex::RegexBuilder as FancyRegexBuilder;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::{Arc, OnceLock, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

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

pub(crate) fn parse_default_vars(raw: &str) -> BTreeMap<String, String> {
    crate::diagnose_rules::parse_risu_variables(raw)
}

pub(crate) fn parse_default_toggles(raw: &str) -> BTreeMap<String, String> {
    crate::diagnose_rules::parse_risu_default_toggles(raw)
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

    pub(crate) fn first_match<'t>(&self, text: &'t str) -> Option<&'t str> {
        match self {
            CompiledRegex::Fast(re) => re.find(text).map(|m| m.as_str()),
            CompiledRegex::Fancy(re) => re.find(text).ok().flatten().map(|m| m.as_str()),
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

pub(crate) fn parse_lore_regex_spec(raw: &str) -> (&str, String, bool) {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        if let Some(last_slash) = trimmed.rfind('/') {
            if last_slash > 0 {
                let flags = &trimmed[last_slash + 1..];
                if flags.chars().all(|c| c.is_ascii_alphabetic()) {
                    let body = &trimmed[1..last_slash];
                    let pat = if body.starts_with(['?', '*', '+', '{']) {
                        &trimmed[..last_slash]
                    } else {
                        body
                    };
                    return (pat, flags.to_string(), true);
                }
            }
        }
    }
    (trimmed, "i".to_string(), false)
}

fn token_matches_haystack(lower_haystack: &str, token: &str, full_word: bool) -> bool {
    let needle = token.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    if !full_word {
        return lower_haystack.contains(&needle);
    }
    lower_haystack.split_whitespace().any(|word| {
        word == needle
            || word.trim_matches(|c: char| !c.is_alphanumeric() && c != '_') == needle
    })
}

fn match_lore_keys(
    haystack: &str,
    lower_haystack: &str,
    keys: &str,
    use_regex: bool,
    full_word: bool,
) -> Option<String> {
    let trimmed = keys.trim();
    if trimmed.is_empty() {
        return None;
    }
    if use_regex {
        let (pat, flags, _) = parse_lore_regex_spec(trimmed);
        if let Ok(re) = compile_cached_regex(pat, &flags) {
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
        if token_matches_haystack(lower_haystack, token, full_word) {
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
    full_word: bool,
) -> Option<String> {
    let trimmed = secondary_keys.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }

    if use_regex {
        let (pat, flags, _) = parse_lore_regex_spec(trimmed);
        let matched = compile_cached_regex(pat, &flags)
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
        .filter(|tok| token_matches_haystack(lower_haystack, tok, full_word))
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

const MAX_REGEX_REPLACE_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

fn max_replace_budget(input_len: usize) -> usize {
    input_len
        .saturating_mul(16)
        .clamp(MAX_REGEX_REPLACE_OUTPUT_BYTES, 64 * 1024 * 1024)
}

fn replace_js_style_fast(
    re: &regex::Regex,
    text: &str,
    replacement: &str,
    global: bool,
) -> String {
    let budget = max_replace_budget(text.len());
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
        let piece = expand_js_replacement(replacement, text, &caps);
        if out.len().saturating_add(piece.len()) > budget {
            out.push_str(&text[m.start()..]);
            return out;
        }
        out.push_str(&piece);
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
    let budget = max_replace_budget(text.len());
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
        let piece = expand_js_replacement(replacement, text, &caps);
        if out.len().saturating_add(piece.len()) > budget {
            out.push_str(&text[m.start()..]);
            return out;
        }
        out.push_str(&piece);
        last_end = m.end();
    }
    out.push_str(&text[last_end..]);
    out
}

pub fn replace_all_js_style(re: &fancy_regex::Regex, text: &str, replacement: &str) -> String {
    replace_js_style(re, text, replacement, true)
}

fn execute_risu_regex_step(
    re: &CompiledRegex,
    current: &str,
    raw_out: &str,
    parsed_flag: &crate::diagnose_rules::ParsedRisuRegexFlag,
) -> String {
    let replacement = raw_out.replace("$n", "\n").replace("{{data}}", "$&");
    let move_top = parsed_flag.move_top || replacement.starts_with("@@move_top");
    let move_bottom = parsed_flag.move_bottom || replacement.starts_with("@@move_bottom");
    if move_top || move_bottom {
        let replace_with = replacement
            .strip_prefix("@@move_top")
            .or_else(|| replacement.strip_prefix("@@move_bottom"))
            .map(str::trim_start)
            .unwrap_or(replacement.as_str());
        if let Some(matched) = re.first_match(current) {
            let moved = re.replace_js_style(matched, replace_with, false);
            let rest = re.replace_js_style(current, "", false);
            return if move_top {
                format!("{moved}\n{rest}")
            } else {
                format!("{rest}\n{moved}")
            };
        }
        return current.to_string();
    }
    if replacement.starts_with("@@emo") || replacement.starts_with("@@inject") {
        let stripped = replacement
            .split_once('\n')
            .map(|(_, r)| r)
            .unwrap_or("");
        if stripped.is_empty() {
            return current.to_string();
        }
        return re.replace_js_style(current, stripped, parsed_flag.js_flags.contains('g'));
    }
    re.replace_js_style(current, &replacement, parsed_flag.js_flags.contains('g'))
}

pub fn simulate_single_regex(
    doc: &WorkspaceDocument,
    rule: &RegexItem,
    sample_text: &str,
    user_name: &str,
    var_overrides: &BTreeMap<String, String>,
    toggle_overrides: &BTreeMap<String, String>,
) -> std::result::Result<String, String> {
    let default_vars = parse_default_vars(&doc.variables);
    let mut vars = var_overrides.clone();
    let mut temp_vars = BTreeMap::new();
    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in toggle_overrides {
        toggles.insert(k.clone(), v.clone());
    }
    let asset_names: Vec<String> = doc.assets.iter().map(|a| a.name.clone()).collect();

    let mut state = SimulationState::new(None);
    let mut expand = |text: &str| {
        eval_cbs_text_with_env(
            text,
            CbsEnv {
                char_desc: &doc.description,
                first_message: &doc.first_message,
                global_note: &doc.global_note,
                personality: &doc.personality,
                scenario: &doc.scenario,
                asset_names: &asset_names,
                default_vars: &default_vars,
                ..CbsEnv::new(&doc.manifest.name, user_name, &mut state)
            },
            &mut vars,
            &mut temp_vars,
            &toggles,
        )
    };
    let first_pass = expand(sample_text);
    if rule.in_pattern.is_empty() {
        return Ok(first_pass);
    }
    let parsed_flag = crate::diagnose_rules::parse_risu_regex_flag(&rule.flag, rule.able_flag);
    let in_pat = if parsed_flag.cbs && rule.in_pattern.contains("{{") {
        expand(&rule.in_pattern)
    } else {
        rule.in_pattern.clone()
    };
    let re = compile_cached_regex(&in_pat, &parsed_flag.js_flags)
        .map_err(|e| format!("정규식 오류: {e}"))?;
    let replaced = execute_risu_regex_step(&re, &first_pass, &rule.out_pattern, &parsed_flag);
    Ok(expand(&replaced))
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

fn effective_prompt_role(p: &crate::workspace::PromptBlockItem) -> &str {
    match p.block_type.to_ascii_lowercase().as_str() {
        "persona" | "description" | "authornote" | "memory" | "lorebook" | "posteverything" => {
            p.role2.as_deref().or(p.role.as_deref()).unwrap_or("system")
        }
        _ => p.role.as_deref().unwrap_or("system"),
    }
}

fn effective_prompt_role_opt(p: &crate::workspace::PromptBlockItem) -> Option<String> {
    match p.block_type.to_ascii_lowercase().as_str() {
        "persona" | "description" | "authornote" | "memory" | "lorebook" | "posteverything" => {
            p.role2.clone().or_else(|| p.role.clone())
        }
        _ => p.role.clone(),
    }
}

fn parse_example_messages(raw: &str, char_name: &str, user_name: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut active_idx: Option<usize> = None;
    let char_prefix = (!char_name.is_empty()).then(|| format!("{}:", char_name.to_lowercase()));
    let user_prefix = (!user_name.is_empty()).then(|| format!("{}:", user_name.to_lowercase()));

    for line in raw.split('\n') {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("<start>") {
            out.push(("system".into(), "[Start a new chat]".into()));
            active_idx = None;
            continue;
        }
        let lower = trimmed.to_lowercase();
        let matched = if lower.starts_with("{{char}}:") {
            Some(("assistant", "{{char}}:".len()))
        } else if lower.starts_with("<bot>:") {
            Some(("assistant", "<bot>:".len()))
        } else if char_prefix
            .as_deref()
            .is_some_and(|p| lower.starts_with(p))
        {
            Some(("assistant", char_name.len() + 1))
        } else if lower.starts_with("{{user}}:") {
            Some(("user", "{{user}}:".len()))
        } else if lower.starts_with("<user>:") {
            Some(("user", "<user>:".len()))
        } else if user_prefix
            .as_deref()
            .is_some_and(|p| lower.starts_with(p))
        {
            Some(("user", user_name.len() + 1))
        } else {
            None
        };

        if let Some((role, prefix_len)) = matched {
            let body = trimmed
                .get(prefix_len..)
                .unwrap_or("")
                .trim_start()
                .to_string();
            out.push((role.into(), body));
            active_idx = Some(out.len() - 1);
        } else if let Some(idx) = active_idx {
            out[idx].1.push('\n');
            out[idx].1.push_str(trimmed);
        }
    }
    out
}

fn match_thought_block(data: &str, open_idx: usize) -> Option<usize> {
    const OPEN: &str = "<Thoughts>";
    const CLOSE: &str = "</Thoughts>";
    let mut depth = 1usize;
    let mut cursor = open_idx + OPEN.len();
    while cursor < data.len() {
        let next_open = data[cursor..].find(OPEN).map(|r| cursor + r);
        let next_close = data[cursor..].find(CLOSE).map(|r| cursor + r);
        let Some(close_idx) = next_close else {
            break;
        };
        if let Some(oi) = next_open {
            if oi < close_idx {
                depth += 1;
                cursor = oi + OPEN.len();
                continue;
            }
        }
        depth -= 1;
        cursor = close_idx + CLOSE.len();
        if depth == 0 {
            return Some(cursor);
        }
    }
    data[open_idx + OPEN.len()..]
        .find(CLOSE)
        .map(|r| open_idx + OPEN.len() + r + CLOSE.len())
}

// Balanced nested `<Thoughts>...</Thoughts>` stripping matching upstream RisuAI PR #1664
// (`src/ts/parser/chatML.ts`) and Uimori (`core/risu-native-messages.ts`).
fn strip_balanced_thought_blocks(data: &str) -> String {
    const OPEN: &str = "<Thoughts>";
    if !data.contains(OPEN) {
        return data.to_string();
    }
    let mut out = String::with_capacity(data.len());
    let mut cursor = 0usize;
    while cursor < data.len() {
        let Some(rel) = data[cursor..].find(OPEN) else {
            out.push_str(&data[cursor..]);
            break;
        };
        let open_idx = cursor + rel;
        let Some(end) = match_thought_block(data, open_idx) else {
            out.push_str(&data[cursor..]);
            break;
        };
        out.push_str(&data[cursor..open_idx]);
        cursor = end;
    }
    out
}

fn parse_chatml_messages(rendered: &str) -> Option<Vec<(String, String)>> {
    let trimmed = rendered.trim();
    if !trimmed.starts_with("<|im_start|>") {
        return None;
    }
    let mut out = Vec::new();
    for part in trimmed.split("<|im_start|>").filter(|s| !s.is_empty()) {
        let mut matched: Option<(&str, usize)> = None;
        for role_tok in ["system", "user", "assistant", "bot", "char"] {
            if let Some(after) = part.strip_prefix(role_tok) {
                if after.starts_with("<|im_sep|>") {
                    matched = Some((role_tok, role_tok.len() + "<|im_sep|>".len()));
                    break;
                }
                if after.starts_with([' ', '\r', '\n']) {
                    matched = Some((role_tok, role_tok.len() + 1));
                    break;
                }
            }
        }
        let (raw_role, skip) = matched?;
        let norm_role = normalize_prompt_role(raw_role);
        let body_raw = part[skip..].trim();
        let body_no_end = body_raw.strip_suffix("<|im_end|>").unwrap_or(body_raw);
        let cleaned = strip_balanced_thought_blocks(body_no_end);
        out.push((norm_role.to_string(), cleaned.trim().to_string()));
    }
    Some(out)
}

fn lore_passes_probability(
    lore: &LorebookItem,
    decorator_prob: Option<i64>,
    seed: u64,
) -> bool {
    let eff_prob = if let Some(p) = decorator_prob {
        if p >= 100 {
            return true;
        }
        if p <= 0 {
            return false;
        }
        p
    } else {
        if lore.use_probability == Some(false) || lore.probability >= 100 {
            return true;
        }
        if lore.probability <= 0 {
            return lore.use_probability != Some(true);
        }
        lore.probability
    };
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
    roll < eff_prob
}

fn match_lore_entry(
    lore: &LorebookItem,
    dec: &LoreDecorators,
    hay: &str,
    lower_hay: &str,
    chat_length: usize,
    fm_index: i64,
) -> Option<String> {
    if dec.force_activate == Some(false) {
        return None;
    }
    if let Some(after) = dec.activate_only_after {
        if (chat_length as i64) < after {
            return None;
        }
    }
    if let Some(every) = dec.activate_only_every {
        if every <= 0 || (chat_length as i64) % every != 0 {
            return None;
        }
    }
    if let Some(greet) = dec.is_greeting {
        if greet != fm_index + 1 {
            return None;
        }
    }

    let full_word = dec.full_word.unwrap_or(false);
    for group in &dec.exclude_keys {
        if group
            .iter()
            .any(|k| token_matches_haystack(lower_hay, k, full_word))
        {
            return None;
        }
    }
    for group in &dec.exclude_keys_all {
        if !group.is_empty()
            && group
                .iter()
                .all(|k| token_matches_haystack(lower_hay, k, full_word))
        {
            return None;
        }
    }

    if dec.force_activate == Some(true) {
        return Some("decorator:@@activate".to_string());
    }

    let mut base_reason = if lore.always_active || lore.mode == "constant" {
        "alwaysActive".to_string()
    } else {
        let primary = match_lore_keys(hay, lower_hay, &lore.keys, lore.use_regex, full_word)?;
        if lore.selective && !lore.secondary_keys.trim().is_empty() {
            let logic = lore.selective_logic.unwrap_or(0);
            let sec = match_secondary_lore_keys(
                hay,
                lower_hay,
                &lore.secondary_keys,
                lore.use_regex,
                logic,
                full_word,
            )?;
            if sec.is_empty() {
                primary
            } else {
                format!("{primary} + {sec}")
            }
        } else {
            primary
        }
    };

    for group in &dec.additional_keys {
        if group.is_empty() {
            continue;
        }
        let hit = group
            .iter()
            .find(|k| token_matches_haystack(lower_hay, k, full_word))?;
        base_reason.push_str(&format!(" + add:{hit}"));
    }

    Some(base_reason)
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
    if range_start == Some(-1000) {
        return turns.to_vec();
    }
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

fn lore_var_id(lore: &LorebookItem, idx: usize) -> String {
    if !lore.id.is_empty() {
        lore.id.clone()
    } else if !lore.comment.is_empty() {
        lore.comment.clone()
    } else {
        format!("lore_{idx}")
    }
}

fn lookup_eff_var<'a>(
    vars: &'a BTreeMap<String, String>,
    default_vars: &'a BTreeMap<String, String>,
    key: &str,
) -> Option<&'a str> {
    vars.get(key)
        .or_else(|| default_vars.get(key))
        .map(String::as_str)
}

pub fn simulate_document(doc: &WorkspaceDocument, req: &SimulateRequest) -> SimulateResult {
    simulate_turn(doc, req, &mut SimulationState::new(req.seed))
}

pub(crate) fn simulate_turn(
    doc: &WorkspaceDocument,
    req: &SimulateRequest,
    state: &mut SimulationState,
) -> SimulateResult {
    simulate_turn_with_overrides(doc, req, state).0
}

pub(crate) fn simulate_turn_with_overrides(
    doc: &WorkspaceDocument,
    req: &SimulateRequest,
    state: &mut SimulationState,
) -> (SimulateResult, BTreeMap<String, String>) {
    let default_vars = parse_default_vars(&doc.variables);
    let mut vars = req.variables.clone();
    let mut temp_vars = BTreeMap::new();

    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in &req.toggles {
        toggles.insert(k.clone(), v.clone());
    }

    let persona = req.persona_prompt.as_deref().unwrap_or("");
    let author_note_raw = req.author_note.as_deref().unwrap_or("");
    let main_prompt_str = if doc.kind == ArtifactKind::Risup {
        doc.description.as_str()
    } else {
        ""
    };
    let jailbreak_str = if doc.kind == ArtifactKind::Risup {
        doc.first_message.as_str()
    } else {
        ""
    };
    let jailbreak_toggle = doc.kind == ArtifactKind::Risup
        && (!jailbreak_str.is_empty()
            || doc
                .prompts
                .iter()
                .any(|p| p.block_type.eq_ignore_ascii_case("jailbreak") && !p.text.trim().is_empty()));
    let first_msg_str = if doc.kind != ArtifactKind::Risup {
        doc.first_message.as_str()
    } else {
        ""
    };
    let ai_model = doc.manifest.ai_model.as_deref().unwrap_or("");
    let max_context = doc.manifest.max_context.unwrap_or(0);
    let asset_names: Vec<String> = doc.assets.iter().map(|a| a.name.clone()).collect();
    let seed = state.seed;

    let fm_index = if doc.kind == ArtifactKind::Charx {
        if let Some(idx) = req.greeting_index {
            if idx < 0 { -1 } else { idx }
        } else if let Some(ref explicit) = req.input_text {
            if *explicit != doc.first_message {
                doc.greetings
                    .iter()
                    .position(|g| g.content == *explicit)
                    .map(|i| i as i64)
                    .unwrap_or(-1)
            } else {
                -1
            }
        } else {
            -1
        }
    } else {
        -1
    };
    let active_greeting = if doc.kind == ArtifactKind::Charx {
        if fm_index < 0 {
            doc.first_message.as_str()
        } else {
            doc.greetings
                .get(fm_index as usize)
                .map(|g| g.content.as_str())
                .unwrap_or("")
        }
    } else {
        first_msg_str
    };

    macro_rules! eval_cbs {
        ($src:expr, $vars_ref:expr, $temp_ref:expr, $slot:expr) => {
            eval_cbs_text_with_env(
                $src,
                CbsEnv {
                    char_desc: &doc.description,
                    personality: &doc.personality,
                    scenario: &doc.scenario,
                    persona,
                    first_message: active_greeting,
                    example_message: &doc.example_message,
                    main_prompt: main_prompt_str,
                    global_note: &doc.global_note,
                    jailbreak: jailbreak_str,
                    jailbreak_toggle,
                    author_note: author_note_raw,
                    chat_role: "char",
                    ai_model,
                    max_context,
                    fm_index,
                    asset_names: &asset_names,
                    default_vars: &default_vars,
                    chat_history: &req.chat_history,
                    current_message: &req.message,
                    default_slot: $slot,
                    ..CbsEnv::new(&doc.manifest.name, &req.user_name, state)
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
    } else if !active_greeting.is_empty() {
        active_greeting.to_string()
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
            let lua_out = run_lua_turn(
                doc,
                LuaTurn {
                    event: req.lua_event.as_deref().unwrap_or(&req.mode),
                    user_message: &req.message,
                    input_text: &before_text,
                    user_name: &req.user_name,
                    persona,
                    chat_history: &req.chat_history,
                    llm_mock: req.llm_mock.as_deref(),
                    active_greeting: (doc.kind == ArtifactKind::Charx).then_some(active_greeting),
                    fm_index,
                    default_vars: &default_vars,
                },
                vars,
                &toggles,
                state,
            );
            vars = lua_out.vars;
            (lua_out.text, lua_out.logs, lua_out.traces, lua_out.error)
        } else {
            (before_text.clone(), Vec::new(), Vec::new(), None)
        };

    let mut active_lore: Vec<ActivatedLore> = Vec::new();
    let local_lore_owned =
        crate::lua_eval::parse_local_lorebook_items(vars.get("__uimori_local_lore"));
    let lore_sorted: Vec<&LorebookItem> = {
        let mut v: Vec<&LorebookItem> = doc
            .lorebook
            .iter()
            .filter(|l| l.mode != "folder" && l.enabled != Some(false))
            .collect();
        for local in &local_lore_owned {
            if let Some(existing) = v.iter_mut().find(|item| item.comment == local.comment) {
                *existing = local;
            } else {
                v.push(local);
            }
        }
        v.sort_by_key(|l| l.insert_order);
        v
    };
    let parsed_lore_decs: Vec<ParsedLoreDecorators> = lore_sorted
        .iter()
        .map(|l| parse_lore_decorators(&l.content))
        .collect();
    let mut rendered_lore_entries: Vec<(usize, &LorebookItem, &LoreDecorators, String)> =
        Vec::new();

    let mut scan_msgs: Vec<&str> = req
        .chat_history
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    if !req.message.is_empty() {
        scan_msgs.push(req.message.as_str());
    }
    let chat_length = scan_msgs.len() + 1;
    let default_scan_depth = req.scan_depth.unwrap_or(10);
    let mut activated_indices: HashSet<usize> = HashSet::new();
    let mut frontier_texts: Vec<String> = Vec::new();

    for (idx, lore) in lore_sorted.iter().enumerate() {
        let parsed = &parsed_lore_decs[idx];
        let dec = &parsed.decorators;
        let entry_var_id = lore_var_id(lore, idx);
        let ka_key = format!("__internal_ka_{entry_var_id}");
        let da_key = format!("__internal_da_{entry_var_id}");
        if dec.dont_activate_after_match
            && lookup_eff_var(&vars, &default_vars, &da_key) == Some("true")
        {
            continue;
        }
        let keep_forced = dec.keep_activate_after_match
            && dec.force_activate != Some(false)
            && lookup_eff_var(&vars, &default_vars, &ka_key) == Some("true");
        let hay = if lore.always_active
            || lore.mode == "constant"
            || dec.force_activate == Some(true)
            || keep_forced
        {
            if dec.exclude_keys.is_empty()
                && dec.exclude_keys_all.is_empty()
                && dec.additional_keys.is_empty()
            {
                String::new()
            } else if dec.scan_depth_all {
                scan_msgs.join("\n")
            } else {
                let entry_depth = dec
                    .scan_depth
                    .unwrap_or_else(|| lore_scan_depth(lore, default_scan_depth));
                if entry_depth == 0 || scan_msgs.is_empty() {
                    req.message.clone()
                } else {
                    let start = scan_msgs.len().saturating_sub(entry_depth);
                    scan_msgs[start..].join("\n")
                }
            }
        } else if dec.scan_depth_all {
            scan_msgs.join("\n")
        } else {
            let entry_depth = dec
                .scan_depth
                .unwrap_or_else(|| lore_scan_depth(lore, default_scan_depth));
            if entry_depth == 0 || scan_msgs.is_empty() {
                req.message.clone()
            } else {
                let start = scan_msgs.len().saturating_sub(entry_depth);
                scan_msgs[start..].join("\n")
            }
        };
        let lower_hay = hay.to_lowercase();

        let matched_reason = if keep_forced {
            Some("decorator:@@keep_activate_after_match".to_string())
        } else {
            match_lore_entry(lore, dec, &hay, &lower_hay, chat_length, fm_index)
        };
        if let Some(reason) = matched_reason {
            if !lore_passes_probability(lore, dec.probability, seed) {
                continue;
            }
            activated_indices.insert(idx);
            // Scoped strictly per entry per upstream RisuAI PR #1552 / Uimori #642.
            if dec.keep_activate_after_match {
                vars.insert(ka_key, "true".into());
            }
            if dec.dont_activate_after_match {
                vars.insert(da_key, "true".into());
            }
            let evaluated = eval_cbs!(&parsed.body, &mut vars, &mut temp_vars, "");
            if !dec.no_recursive_search
                && !lore_extra_bool(lore, "preventRecursion", "prevent_recursion")
            {
                frontier_texts.push(evaluated.clone());
            }
            active_lore.push(ActivatedLore {
                comment: lore.comment.clone(),
                file_path: lore.file_path.clone(),
                insert_order: lore.insert_order,
                reason,
                estimated_tokens: estimate_tokens(&evaluated),
            });
            rendered_lore_entries.push((idx, lore, dec, evaluated));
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
                let parsed = &parsed_lore_decs[idx];
                let dec = &parsed.decorators;
                if activated_indices.contains(&idx)
                    || dec.unrecursive
                    || lore_extra_bool(lore, "excludeRecursion", "exclude_recursion")
                {
                    continue;
                }
                let entry_var_id = lore_var_id(lore, idx);
                let ka_key = format!("__internal_ka_{entry_var_id}");
                let da_key = format!("__internal_da_{entry_var_id}");
                if dec.dont_activate_after_match
                    && lookup_eff_var(&vars, &default_vars, &da_key) == Some("true")
                {
                    continue;
                }
                if let Some(reason) =
                    match_lore_entry(lore, dec, &rec_hay, &rec_lower, chat_length, fm_index)
                {
                    if !lore_passes_probability(lore, dec.probability, seed) {
                        continue;
                    }
                    activated_indices.insert(idx);
                    if dec.keep_activate_after_match {
                        vars.insert(ka_key, "true".into());
                    }
                    if dec.dont_activate_after_match {
                        vars.insert(da_key, "true".into());
                    }
                    let evaluated = eval_cbs!(&parsed.body, &mut vars, &mut temp_vars, "");
                    if !dec.no_recursive_search
                        && !lore_extra_bool(lore, "preventRecursion", "prevent_recursion")
                    {
                        next_frontier.push(evaluated.clone());
                    }
                    active_lore.push(ActivatedLore {
                        comment: lore.comment.clone(),
                        file_path: lore.file_path.clone(),
                        insert_order: lore.insert_order,
                        reason: format!("recursion({round}):{reason}"),
                        estimated_tokens: estimate_tokens(&evaluated),
                    });
                    rendered_lore_entries.push((idx, lore, dec, evaluated));
                }
            }
            frontier_texts = next_frontier;
        }
    }

    struct PendingLoreInject {
        src_pos: usize,
        target: String,
        rep_param: Option<String>,
        pre_param: Option<String>,
        payload: String,
    }
    let mut consumed_inject_lore: HashSet<usize> = HashSet::new();
    let inject_ops: Vec<PendingLoreInject> = rendered_lore_entries
        .iter()
        .enumerate()
        .filter_map(|(pos, (_, _, dec, text))| {
            let target = dec.inject_lore.as_ref()?;
            Some(PendingLoreInject {
                src_pos: pos,
                target: target.clone(),
                rep_param: dec.inject_replace.clone(),
                pre_param: dec.inject_prepend.clone(),
                payload: text.clone(),
            })
        })
        .collect();
    for PendingLoreInject {
        src_pos,
        target,
        rep_param,
        pre_param,
        payload,
    } in inject_ops
    {
        consumed_inject_lore.insert(src_pos);
        if let Some((_, _, _, dest_text)) = rendered_lore_entries
            .iter_mut()
            .enumerate()
            .find(|(pos, (orig_idx, l, _, _))| {
                *pos != src_pos
                    && ((l.comment == target && !l.comment.is_empty())
                        || format!("lorebook {orig_idx}") == target)
            })
            .map(|(_, entry)| entry)
        {
            if let Some(param) = rep_param {
                if !param.is_empty() {
                    *dest_text = dest_text.replace(&param, &payload);
                } else {
                    *dest_text = payload;
                }
            } else if let Some(param) = pre_param {
                if !param.is_empty() {
                    if let Some(at) = dest_text.find(&param) {
                        dest_text.insert_str(at, &payload);
                    } else {
                        *dest_text = format!("{payload}\n{dest_text}");
                    }
                } else {
                    *dest_text = format!("{payload}\n{dest_text}");
                }
            } else {
                if !dest_text.is_empty() {
                    dest_text.push('\n');
                }
                dest_text.push_str(&payload);
            }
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
            let btype = p.block_type.to_ascii_lowercase();
            let eff_role = effective_prompt_role_opt(p);
            if btype == "cache" {
                prompt_blocks.push(SimulatedPromptBlock {
                    id: p.id.clone(),
                    file_path: p.file_path.clone(),
                    block_type: p.block_type.clone(),
                    role: eff_role,
                    name: p.name.clone(),
                    active: false,
                    rendered_text: String::new(),
                    estimated_tokens: 0,
                });
                continue;
            }
            let global_note_src = if matches!(btype.as_str(), "plain" | "jailbreak" | "cot")
                && p.type2.as_deref() == Some("globalNote")
                && !doc.global_note.is_empty()
            {
                Some(doc.global_note.replace("{{original}}", &p.text))
            } else {
                None
            };
            let raw_src: Option<&str> = if let Some(ref gn) = global_note_src {
                Some(gn.as_str())
            } else if !p.text.is_empty() {
                Some(p.text.as_str())
            } else if let Some(fmt) = p.inner_format.as_deref().filter(|s| !s.is_empty()) {
                Some(fmt)
            } else if btype == "authornote" {
                p.default_text.as_deref().filter(|s| !s.is_empty())
            } else {
                None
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
                    role: eff_role,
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
                    role: eff_role,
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

    let mut candidate_regex: Vec<(usize, &RegexItem, crate::diagnose_rules::ParsedRisuRegexFlag)> =
        doc.regex_scripts
            .iter()
            .enumerate()
            .filter_map(|(idx, rule)| {
                let rtype = normalize_regex_type(&rule.regex_type);
                if rtype == "disabled" || rtype != target_mode || rule.in_pattern.is_empty() {
                    return None;
                }
                let parsed =
                    crate::diagnose_rules::parse_risu_regex_flag(&rule.flag, rule.able_flag);
                Some((idx, rule, parsed))
            })
            .collect();
    candidate_regex.sort_by(|a, b| b.2.order.cmp(&a.2.order).then_with(|| a.0.cmp(&b.0)));

    for (_, rule, parsed_flag) in candidate_regex {
        let in_pat = if parsed_flag.cbs && rule.in_pattern.contains("{{") {
            eval_cbs!(&rule.in_pattern, &mut vars, &mut temp_vars, "")
        } else {
            rule.in_pattern.clone()
        };
        if let Ok(re) = compile_cached_regex(&in_pat, &parsed_flag.js_flags) {
            let mut replaced =
                execute_risu_regex_step(&re, &current, &rule.out_pattern, &parsed_flag);
            if replaced != current {
                if replaced.contains("{{") {
                    replaced = eval_cbs!(&replaced, &mut vars, &mut temp_vars, "");
                }
                applied_regex.push(if rule.comment.is_empty() {
                    rule.in_pattern.clone()
                } else {
                    rule.comment.clone()
                });
                current = replaced;
            }
        }
    }

    let after_regex = current;

    let mut before_char_lore = Vec::new();
    let mut after_char_lore = Vec::new();
    let mut depth_lore: Vec<(usize, &'static str, String)> = Vec::new();
    let mut reverse_depth_lore: Vec<(usize, &'static str, String)> = Vec::new();
    let mut post_everything_lore: Vec<(&'static str, String)> = Vec::new();
    let mut pt_lore: HashMap<String, Vec<String>> = HashMap::new();
    for (entry_pos, (_, lore, dec, text)) in rendered_lore_entries.iter().enumerate() {
        if consumed_inject_lore.contains(&entry_pos) || text.trim().is_empty() {
            continue;
        }
        let role = dec.role.unwrap_or_else(|| lore_depth_role(lore));
        if dec.end {
            post_everything_lore.push((role, text.clone()));
        } else if let Some(d) = dec.depth {
            depth_lore.push((d.max(0) as usize, role, text.clone()));
        } else if let Some(rd) = dec.reverse_depth {
            reverse_depth_lore.push((rd.max(0) as usize, role, text.clone()));
        } else if let Some(ref pos) = dec.position {
            if let Some(pt_key) = pos.strip_prefix("pt_") {
                pt_lore
                    .entry(pt_key.to_ascii_lowercase())
                    .or_default()
                    .push(text.clone());
            } else if pos == "before_desc" {
                before_char_lore.push(text.clone());
            } else {
                after_char_lore.push(text.clone());
            }
        } else {
            match lore.position.as_str() {
                "after_char" => after_char_lore.push(text.clone()),
                "at_depth" => depth_lore.push((lore.depth.max(0) as usize, role, text.clone())),
                _ => before_char_lore.push(text.clone()),
            }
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
    for (rd, role, text) in &reverse_depth_lore {
        let pos = (*rd).min(base_turns.len());
        depth_buckets
            .entry(pos)
            .or_default()
            .push((*role, text.clone()));
    }
    for (d, role, text) in &depth_lore {
        let pos = base_turns.len().saturating_sub(*d);
        depth_buckets
            .entry(pos)
            .or_default()
            .push((*role, text.clone()));
    }
    let mut conversation_turns: Vec<CompiledPromptMessage> =
        Vec::with_capacity(base_turns.len() + depth_lore.len() + reverse_depth_lore.len());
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

    let mut example_turns: Vec<CompiledPromptMessage> = Vec::new();
    if !doc.example_message.trim().is_empty() {
        for (ex_role, ex_raw) in
            parse_example_messages(&doc.example_message, &doc.manifest.name, &req.user_name)
        {
            let ex_eval = eval_cbs!(&ex_raw, &mut compile_vars, &mut compile_temp, "");
            push_compiled_msg(&mut example_turns, &ex_role, "example_message", ex_eval);
        }
    }

    let mut compiled_messages: Vec<CompiledPromptMessage> = Vec::new();
    let eval_desc = eval_cbs!(&doc.description, &mut compile_vars, &mut compile_temp, "");
    let eval_global_note = eval_cbs!(&doc.global_note, &mut compile_vars, &mut compile_temp, "");
    let eval_persona = eval_cbs!(persona, &mut compile_vars, &mut compile_temp, "");
    let eval_author_note = eval_cbs!(
        author_note_raw,
        &mut compile_vars,
        &mut compile_temp,
        ""
    );

    if doc.kind == ArtifactKind::Risup && !doc.prompts.is_empty() {
        let pid = req.prompt_id.as_deref().unwrap_or("");
        let reuse_first_pass = use_risup_prompts && after_lua == before_text;
        let mut pb_cursor = 0usize;
        let mut consumed_pt: HashSet<String> = HashSet::new();
        let mut emitted_post_everything = false;
        let all_non_depth_lore = before_char_lore
            .iter()
            .chain(after_char_lore.iter())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut chat_block_turns =
            Vec::with_capacity(example_turns.len() + conversation_turns.len());
        chat_block_turns.extend(example_turns.iter().cloned());
        chat_block_turns.extend(conversation_turns.iter().cloned());

        for p in doc
            .prompts
            .iter()
            .filter(|p| matches_prompt_filter(p, pid))
        {
            let cached_pb = if reuse_first_pass {
                let item = prompt_blocks.get(pb_cursor);
                pb_cursor += 1;
                item
            } else {
                None
            };
            let btype = p.block_type.to_ascii_lowercase();
            let role = effective_prompt_role(p);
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
                "cache" => {}
                "chat" => {
                    for m in slice_chat_range(
                        &chat_block_turns,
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
                    let an_val = if !eval_author_note.trim().is_empty() {
                        eval_author_note.clone()
                    } else if let Some(def) =
                        p.default_text.as_deref().filter(|s| !s.trim().is_empty())
                    {
                        eval_cbs!(def, &mut compile_vars, &mut compile_temp, "")
                    } else {
                        String::new()
                    };
                    let text = wrap_slot!(&an_val);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                "memory" => {
                    if !p.text.is_empty() {
                        let base = if let Some(pb) = cached_pb {
                            pb.rendered_text.clone()
                        } else {
                            eval_cbs!(&p.text, &mut compile_vars, &mut compile_temp, "")
                        };
                        let text = wrap_slot!(&base);
                        push_compiled_msg(&mut compiled_messages, role, source, text);
                    }
                }
                "posteverything" => {
                    emitted_post_everything = true;
                    if !p.text.is_empty() {
                        let base = if let Some(pb) = cached_pb {
                            pb.rendered_text.clone()
                        } else {
                            eval_cbs!(&p.text, &mut compile_vars, &mut compile_temp, "")
                        };
                        let text = wrap_slot!(&base);
                        push_compiled_msg(&mut compiled_messages, role, source, text);
                    }
                    for (pe_role, pe_text) in &post_everything_lore {
                        let wrapped = wrap_slot!(pe_text);
                        push_compiled_msg(
                            &mut compiled_messages,
                            pe_role,
                            "lorebook:post_everything",
                            wrapped,
                        );
                    }
                }
                "globalnote" => {
                    let base = if let Some(pb) = cached_pb.filter(|_| !p.text.is_empty()) {
                        pb.rendered_text.clone()
                    } else if !doc.global_note.is_empty() {
                        let expanded = doc.global_note.replace("{{original}}", &p.text);
                        eval_cbs!(&expanded, &mut compile_vars, &mut compile_temp, "")
                    } else if !p.text.is_empty() {
                        eval_cbs!(&p.text, &mut compile_vars, &mut compile_temp, "")
                    } else {
                        String::new()
                    };
                    let text = wrap_slot!(&base);
                    push_compiled_msg(&mut compiled_messages, role, source, text);
                }
                "chatml" => {
                    if !p.text.is_empty() {
                        let rendered = if let Some(pb) = cached_pb {
                            pb.rendered_text.clone()
                        } else {
                            eval_cbs!(&p.text, &mut compile_vars, &mut compile_temp, "")
                        };
                        if let Some(parts) = parse_chatml_messages(&rendered) {
                            for (part_role, part_text) in parts {
                                push_compiled_msg(&mut compiled_messages, &part_role, source, part_text);
                            }
                        } else {
                            push_compiled_msg(&mut compiled_messages, role, source, rendered);
                        }
                    }
                }
                _ => {
                    if let Some(pb) = cached_pb {
                        if pb.active && !p.text.is_empty() {
                            push_compiled_msg(
                                &mut compiled_messages,
                                role,
                                source,
                                pb.rendered_text.clone(),
                            );
                        }
                    } else {
                        let effective_src =
                            if matches!(btype.as_str(), "plain" | "jailbreak" | "cot")
                                && p.type2.as_deref() == Some("globalNote")
                                && !doc.global_note.is_empty()
                            {
                                doc.global_note.replace("{{original}}", &p.text)
                            } else {
                                p.text.clone()
                            };
                        if !effective_src.is_empty() {
                            let rendered = eval_cbs!(
                                &effective_src,
                                &mut compile_vars,
                                &mut compile_temp,
                                ""
                            );
                            push_compiled_msg(&mut compiled_messages, role, source, rendered);
                        }
                    }
                }
            }

            let match_keys = [
                p.name.as_deref().map(|s| s.to_ascii_lowercase()),
                p.type2.as_deref().map(|s| s.to_ascii_lowercase()),
            ];
            for key in match_keys.into_iter().flatten() {
                if let Some(items) = pt_lore.get(&key) {
                    if consumed_pt.insert(key.clone()) {
                        for item_text in items {
                            push_compiled_msg(
                                &mut compiled_messages,
                                role,
                                format!("lorebook:pt_{key}"),
                                item_text.clone(),
                            );
                        }
                    }
                }
            }
        }

        for (key, items) in &pt_lore {
            if !consumed_pt.contains(key) {
                for item_text in items {
                    push_compiled_msg(
                        &mut compiled_messages,
                        "system",
                        format!("lorebook:pt_{key}"),
                        item_text.clone(),
                    );
                }
            }
        }
        if !emitted_post_everything {
            for (pe_role, pe_text) in &post_everything_lore {
                push_compiled_msg(
                    &mut compiled_messages,
                    pe_role,
                    "lorebook:post_everything",
                    pe_text.clone(),
                );
            }
        }
    } else if doc.kind == ArtifactKind::Risup && !doc.manifest.formatting_order.is_empty() {
        let all_non_depth_lore = before_char_lore
            .iter()
            .chain(after_char_lore.iter())
            .chain(pt_lore.values().flatten())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n");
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
                    compiled_messages.extend(example_turns.iter().cloned());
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
        for (pe_role, pe_text) in &post_everything_lore {
            push_compiled_msg(
                &mut compiled_messages,
                pe_role,
                "lorebook:post_everything",
                pe_text.clone(),
            );
        }
    } else {
        for items in pt_lore.values() {
            after_char_lore.extend(items.iter().cloned());
        }
        if !before_char_lore.is_empty() {
            push_compiled_msg(
                &mut compiled_messages,
                "system",
                "lorebook:before_char",
                before_char_lore.join("\n\n"),
            );
        }
        push_compiled_msg(&mut compiled_messages, "system", "description", eval_desc);
        if !doc.personality.trim().is_empty() {
            let eval_pers = eval_cbs!(&doc.personality, &mut compile_vars, &mut compile_temp, "");
            push_compiled_msg(&mut compiled_messages, "system", "personality", eval_pers);
        }
        if !doc.scenario.trim().is_empty() {
            let eval_scen = eval_cbs!(&doc.scenario, &mut compile_vars, &mut compile_temp, "");
            push_compiled_msg(&mut compiled_messages, "system", "scenario", eval_scen);
        }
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
        compiled_messages.extend(example_turns);
        compiled_messages.extend(conversation_turns);
        push_compiled_msg(&mut compiled_messages, "system", "author_note", eval_author_note);
        if doc.kind == ArtifactKind::Risup && !doc.first_message.is_empty() {
            let eval_jb = eval_cbs!(&doc.first_message, &mut compile_vars, &mut compile_temp, "");
            push_compiled_msg(&mut compiled_messages, "system", "jailbreak", eval_jb);
        }
        for (pe_role, pe_text) in &post_everything_lore {
            push_compiled_msg(
                &mut compiled_messages,
                pe_role,
                "lorebook:post_everything",
                pe_text.clone(),
            );
        }
    }

    let unexpanded_cbs = collect_unexpanded_cbs(&after_regex, &compiled_messages);

    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&after_regex) + lore_tokens;

    let mut resolved_variables = default_vars;
    for (k, v) in &vars {
        resolved_variables.insert(k.clone(), v.clone());
    }

    (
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
            resolved_variables,
            estimated_tokens,
        },
        vars,
    )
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
