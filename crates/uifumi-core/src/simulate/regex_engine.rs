use super::{
    cbs_eval::{eval_cbs_text_with_env, CbsEnv},
    turn::TurnCbs,
    SimulationState,
};
use crate::{
    codec_charx::normalize_regex_type,
    diagnose_rules::{parse_risu_regex_flag, ParsedRisuRegexFlag},
    workspace::{RegexItem, WorkspaceDocument},
};
use fancy_regex::RegexBuilder as FancyRegexBuilder;
use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock, RwLock},
};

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

fn replace_js_style_fast(re: &regex::Regex, text: &str, replacement: &str, global: bool) -> String {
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
    parsed_flag: &ParsedRisuRegexFlag,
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
        let stripped = replacement.split_once('\n').map(|(_, r)| r).unwrap_or("");
        if stripped.is_empty() {
            return current.to_string();
        }
        return re.replace_js_style(current, stripped, parsed_flag.js_flags.contains('g'));
    }
    re.replace_js_style(current, &replacement, parsed_flag.js_flags.contains('g'))
}

fn compile_rule(
    rule: &RegexItem,
    flags: &ParsedRisuRegexFlag,
    expand: impl FnOnce(&str) -> String,
) -> Result<Arc<CompiledRegex>, String> {
    let pattern = if flags.cbs && rule.in_pattern.contains("{{") {
        Cow::Owned(expand(&rule.in_pattern))
    } else {
        Cow::Borrowed(rule.in_pattern.as_str())
    };
    compile_cached_regex(&pattern, &flags.js_flags)
}

pub(super) fn apply_rules(cbs: &mut TurnCbs<'_>, text: &str) -> (String, Vec<String>) {
    let input = cbs.input;
    let target = normalize_regex_type(&input.req.mode);
    let mut rules = input
        .doc
        .regex_scripts
        .iter()
        .filter_map(|rule| {
            let mode = normalize_regex_type(&rule.regex_type);
            if mode == "disabled" || mode != target || rule.in_pattern.is_empty() {
                return None;
            }
            Some((rule, parse_risu_regex_flag(&rule.flag, rule.able_flag)))
        })
        .collect::<Vec<_>>();
    // Stable sort keeps document order for equally ranked rules.
    rules.sort_by_key(|(_, flags)| Reverse(flags.order));

    let mut current = text.to_string();
    let mut applied = Vec::new();
    for (rule, flags) in rules {
        let Ok(re) = compile_rule(rule, &flags, |pattern| cbs.eval(pattern)) else {
            continue;
        };
        let replaced = execute_risu_regex_step(&re, &current, &rule.out_pattern, &flags);
        if replaced == current {
            continue;
        }
        current = if replaced.contains("{{") {
            cbs.eval(&replaced)
        } else {
            replaced
        };
        applied.push(if rule.comment.is_empty() {
            rule.in_pattern.clone()
        } else {
            rule.comment.clone()
        });
    }
    (current, applied)
}

pub fn simulate_single_regex(
    doc: &WorkspaceDocument,
    rule: &RegexItem,
    sample_text: &str,
    user_name: &str,
    var_overrides: &BTreeMap<String, String>,
    toggle_overrides: &BTreeMap<String, String>,
) -> std::result::Result<String, String> {
    let default_vars = crate::diagnose_rules::parse_risu_variables(&doc.variables);
    let mut vars = var_overrides.clone();
    let mut temp_vars = BTreeMap::new();
    let mut toggles = crate::diagnose_rules::parse_risu_default_toggles(&doc.toggles);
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
    let flags = parse_risu_regex_flag(&rule.flag, rule.able_flag);
    let re = compile_rule(rule, &flags, &mut expand).map_err(|e| format!("정규식 오류: {e}"))?;
    let replaced = execute_risu_regex_step(&re, &first_pass, &rule.out_pattern, &flags);
    Ok(expand(&replaced))
}
