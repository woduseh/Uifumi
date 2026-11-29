use crate::{
    workspace::{load_workspace, LorebookItem, WorkspaceDocument},
    Result,
};
use fancy_regex::RegexBuilder as FancyRegexBuilder;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulateRequest {
    #[serde(default)]
    pub message: String,
    #[serde(default = "default_sim_mode")]
    pub mode: String,
    #[serde(default = "default_user_name")]
    pub user_name: String,
    #[serde(default)]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    pub input_text: Option<String>,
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
pub struct ActivatedLore {
    pub comment: String,
    pub file_path: String,
    pub insert_order: i64,
    pub reason: String,
    pub estimated_tokens: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulateResult {
    pub active_lore: Vec<ActivatedLore>,
    pub before_text: String,
    pub after_cbs: String,
    pub after_regex: String,
    pub applied_regex: Vec<String>,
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

fn parse_default_vars(raw: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            map.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    map
}

fn parse_default_toggles(raw: &str) -> BTreeMap<String, String> {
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

fn compile_fancy_regex(pattern: &str, flag: &str) -> std::result::Result<fancy_regex::Regex, fancy_regex::Error> {
    let mut prefix = String::new();
    if flag.contains('i') {
        prefix.push('i');
    }
    if flag.contains('m') {
        prefix.push('m');
    }
    if flag.contains('s') {
        prefix.push('s');
    }
    let full = if prefix.is_empty() {
        pattern.to_string()
    } else {
        format!("(?{prefix}){pattern}")
    };
    FancyRegexBuilder::new(&full).backtrack_limit(250_000).build()
}

fn match_lore_keys(haystack: &str, keys: &str, use_regex: bool) -> Option<String> {
    let trimmed = keys.trim();
    if trimmed.is_empty() {
        return None;
    }
    if use_regex {
        if let Ok(re) = compile_fancy_regex(trimmed, "i") {
            if re.is_match(haystack).unwrap_or(false) {
                return Some(format!("regex:{trimmed}"));
            }
        }
        return None;
    }
    let lower_hay = haystack.to_lowercase();
    for token in trimmed.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if lower_hay.contains(&token.to_lowercase()) {
            return Some(format!("key:{token}"));
        }
    }
    None
}

struct CbsCtx<'a> {
    char_name: &'a str,
    user_name: &'a str,
    vars: &'a mut BTreeMap<String, String>,
    toggles: &'a BTreeMap<String, String>,
    slots: BTreeMap<String, String>,
    default_slot: String,
}

fn is_truthy(val: &str) -> bool {
    let t = val.trim().to_ascii_lowercase();
    t == "1" || t == "true"
}

fn to_f64(val: &str) -> Option<f64> {
    val.trim().parse::<f64>().ok()
}

fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return "0".into();
    }
    if (n.fract()).abs() < 1e-9 {
        format!("{}", n.round() as i64)
    } else {
        let s = format!("{n:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn split_top_level_colons(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < len {
        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            depth += 1;
            i += 2;
        } else if i + 1 < len && bytes[i] == b'}' && bytes[i + 1] == b'}' && depth > 0 {
            depth -= 1;
            i += 2;
        } else if depth == 0 && i + 1 < len && bytes[i] == b':' && bytes[i + 1] == b':' {
            parts.push(input[start..i].to_string());
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(input[start..].to_string());
    parts
}

fn find_matching_close(text: &str, open_end: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut depth = 1usize;
    let mut j = open_end;
    while j + 1 < len && depth > 0 {
        if bytes[j] == b'{' && bytes[j + 1] == b'{' {
            depth += 1;
            j += 2;
        } else if bytes[j] == b'}' && bytes[j + 1] == b'}' {
            depth -= 1;
            j += 2;
        } else {
            j += 1;
        }
    }
    if depth == 0 {
        Some(j)
    } else {
        None
    }
}

fn is_block_opener(inner: &str) -> Option<&'static str> {
    let trimmed = inner.trim();
    let head = trimmed
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match head.as_str() {
        "#when" => Some("when"),
        "#if" | "#if_pure" => Some("if"),
        "#each" | ":each" => Some("each"),
        "#puredisplay" | "#pure" => Some("puredisplay"),
        "#escape" => Some("escape"),
        _ => None,
    }
}

fn is_block_closer(inner: &str, expected: &str) -> bool {
    let t = inner.trim().to_ascii_lowercase();
    if t == "/" {
        return true;
    }
    match expected {
        "when" => t == "/when",
        "if" => t == "/if" || t == "/if_pure" || t == "/when",
        "each" => t == "/each",
        "puredisplay" => t == "/puredisplay" || t == "/pure",
        "escape" => t == "/escape",
        _ => false,
    }
}

/// Find the matching closing block tag starting after the opening `{{...}}` tag.
/// Returns `(then_body, optional_else_body, next_byte_index)`.
fn extract_block_body<'a>(
    text: &'a str,
    body_start: usize,
    kind: &str,
    allow_else: bool,
) -> Option<(&'a str, Option<&'a str>, usize)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = body_start;
    let mut nested_blocks: Vec<&'static str> = Vec::new();
    let mut else_range: Option<(usize, usize)> = None;

    while i + 1 < len {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let close_end = find_matching_close(text, i + 2)?;
            let inner = &text[i + 2..close_end - 2];
            let trimmed = inner.trim();

            if !trimmed.starts_with("//") {
                if let Some(sub) = is_block_opener(trimmed) {
                    nested_blocks.push(sub);
                } else if trimmed.eq_ignore_ascii_case(":else") {
                    if nested_blocks.is_empty() && allow_else && else_range.is_none() {
                        else_range = Some((i, close_end));
                    }
                } else if trimmed.starts_with('/') {
                    if nested_blocks.is_empty() {
                        if is_block_closer(trimmed, kind) {
                            return Some(match else_range {
                                Some((es, ee)) => {
                                    (&text[body_start..es], Some(&text[ee..i]), close_end)
                                }
                                None => (&text[body_start..i], None, close_end),
                            });
                        }
                    } else if let Some(&top) = nested_blocks.last() {
                        if is_block_closer(trimmed, top) {
                            nested_blocks.pop();
                        }
                    }
                }
            }
            i = close_end;
        } else {
            i += 1;
        }
    }
    None
}

fn trim_when_branch(s: &str, keep: bool) -> &str {
    if keep {
        return s;
    }
    let s = s.strip_prefix('\n').unwrap_or(s);
    s.strip_suffix('\n').unwrap_or(s)
}

fn eval_single_comparison(expr: &str) -> Option<bool> {
    for (op, cmp_fn) in [
        (">=", (|a: &str, b: &str| match (to_f64(a), to_f64(b)) { (Some(x), Some(y)) => x >= y, _ => a >= b }) as fn(&str, &str) -> bool),
        ("<=", (|a, b| match (to_f64(a), to_f64(b)) { (Some(x), Some(y)) => x <= y, _ => a <= b }) as fn(&str, &str) -> bool),
        ("!=", (|a, b| a.trim() != b.trim()) as fn(&str, &str) -> bool),
        ("==", (|a, b| a.trim() == b.trim()) as fn(&str, &str) -> bool),
        (">", (|a, b| match (to_f64(a), to_f64(b)) { (Some(x), Some(y)) => x > y, _ => a > b }) as fn(&str, &str) -> bool),
        ("<", (|a, b| match (to_f64(a), to_f64(b)) { (Some(x), Some(y)) => x < y, _ => a < b }) as fn(&str, &str) -> bool),
    ] {
        if let Some((lhs, rhs)) = expr.split_once(op) {
            return Some(cmp_fn(lhs.trim(), rhs.trim()));
        }
    }
    None
}

fn eval_when_condition(tokens: &[String], ctx: &mut CbsCtx<'_>) -> bool {
    if tokens.is_empty() {
        return false;
    }

    // Split on top-level `or` (lowest precedence)
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.eq_ignore_ascii_case("or") && idx > 0 && idx + 1 < tokens.len() {
            return eval_when_condition(&tokens[..idx], ctx)
                || eval_when_condition(&tokens[idx + 1..], ctx);
        }
    }
    // Split on top-level `and`
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.eq_ignore_ascii_case("and") && idx > 0 && idx + 1 < tokens.len() {
            return eval_when_condition(&tokens[..idx], ctx)
                && eval_when_condition(&tokens[idx + 1..], ctx);
        }
    }

    // Prefix `not`
    if tokens[0].eq_ignore_ascii_case("not") {
        return !eval_when_condition(&tokens[1..], ctx);
    }

    // Prefix `var::name`
    if tokens[0].eq_ignore_ascii_case("var") && tokens.len() >= 2 {
        let key = eval_cbs_with_ctx(&tokens[1], ctx);
        let val = ctx.vars.get(key.trim()).map(|s| s.as_str()).unwrap_or("");
        return is_truthy(val);
    }

    // Prefix `toggle::name`
    if tokens[0].eq_ignore_ascii_case("toggle") && tokens.len() >= 2 {
        let key = eval_cbs_with_ctx(&tokens[1], ctx);
        let k = key.trim();
        let val = ctx
            .toggles
            .get(k)
            .or_else(|| ctx.vars.get(&format!("toggle_{k}")))
            .map(|s| s.as_str())
            .unwrap_or("");
        return is_truthy(val);
    }

    // Binary operator: `A::op::B`
    if tokens.len() >= 3 {
        let op = tokens[1].trim().to_ascii_lowercase();
        let lhs_raw = eval_cbs_with_ctx(&tokens[0], ctx);
        let rhs_raw = eval_cbs_with_ctx(&tokens[2..].join("::"), ctx);
        let lhs = lhs_raw.trim();
        let rhs = rhs_raw.trim();
        match op.as_str() {
            "is" | "==" => return lhs == rhs,
            "isnot" | "!=" => return lhs != rhs,
            ">" => return match (to_f64(lhs), to_f64(rhs)) { (Some(a), Some(b)) => a > b, _ => lhs > rhs },
            "<" => return match (to_f64(lhs), to_f64(rhs)) { (Some(a), Some(b)) => a < b, _ => lhs < rhs },
            ">=" => return match (to_f64(lhs), to_f64(rhs)) { (Some(a), Some(b)) => a >= b, _ => lhs >= rhs },
            "<=" => return match (to_f64(lhs), to_f64(rhs)) { (Some(a), Some(b)) => a <= b, _ => lhs <= rhs },
            "vis" => {
                let v = ctx.vars.get(lhs).map(|s| s.trim()).unwrap_or("");
                return v == rhs;
            }
            "visnot" => {
                let v = ctx.vars.get(lhs).map(|s| s.trim()).unwrap_or("");
                return v != rhs;
            }
            "tis" => {
                let v = ctx
                    .toggles
                    .get(lhs)
                    .or_else(|| ctx.vars.get(&format!("toggle_{lhs}")))
                    .map(|s| s.trim())
                    .unwrap_or("");
                return v == rhs;
            }
            "tisnot" => {
                let v = ctx
                    .toggles
                    .get(lhs)
                    .or_else(|| ctx.vars.get(&format!("toggle_{lhs}")))
                    .map(|s| s.trim())
                    .unwrap_or("");
                return v != rhs;
            }
            _ => {}
        }
    }

    // Single expression (evaluate CBS inside first, then check shorthand `==`, `>=`, etc. or truthy)
    let evaluated = eval_cbs_with_ctx(&tokens.join("::"), ctx);
    if let Some(cmp) = eval_single_comparison(&evaluated) {
        return cmp;
    }
    is_truthy(&evaluated)
}

fn eval_calc_expr(expr: &str, vars: &BTreeMap<String, String>) -> f64 {
    // Expand $var references
    let mut expanded = String::with_capacity(expr.len());
    let chars: Vec<char> = expr.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            let mut j = i + 1;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            if j > i + 1 {
                let name: String = chars[i + 1..j].iter().collect();
                let val = vars
                    .get(&name)
                    .and_then(|s| to_f64(s))
                    .unwrap_or(0.0);
                expanded.push_str(&val.to_string());
                i = j;
                continue;
            }
        }
        expanded.push(chars[i]);
        i += 1;
    }

    struct CalcParser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }
    impl<'a> CalcParser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn parse_expr(&mut self) -> f64 {
            let mut val = self.parse_term();
            loop {
                self.skip_ws();
                if self.pos >= self.bytes.len() {
                    break;
                }
                match self.bytes[self.pos] {
                    b'+' => {
                        self.pos += 1;
                        val += self.parse_term();
                    }
                    b'-' => {
                        self.pos += 1;
                        val -= self.parse_term();
                    }
                    _ => break,
                }
            }
            val
        }
        fn parse_term(&mut self) -> f64 {
            let mut val = self.parse_factor();
            loop {
                self.skip_ws();
                if self.pos >= self.bytes.len() {
                    break;
                }
                match self.bytes[self.pos] {
                    b'*' => {
                        self.pos += 1;
                        val *= self.parse_factor();
                    }
                    b'/' => {
                        self.pos += 1;
                        let rhs = self.parse_factor();
                        val = if rhs.abs() < 1e-12 { 0.0 } else { val / rhs };
                    }
                    b'%' => {
                        self.pos += 1;
                        let rhs = self.parse_factor();
                        val = if rhs.abs() < 1e-12 { 0.0 } else { val % rhs };
                    }
                    _ => break,
                }
            }
            val
        }
        fn parse_factor(&mut self) -> f64 {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                return 0.0;
            }
            if self.bytes[self.pos] == b'-' {
                self.pos += 1;
                return -self.parse_factor();
            }
            if self.bytes[self.pos] == b'+' {
                self.pos += 1;
                return self.parse_factor();
            }
            if self.bytes[self.pos] == b'(' {
                self.pos += 1;
                let v = self.parse_expr();
                self.skip_ws();
                if self.pos < self.bytes.len() && self.bytes[self.pos] == b')' {
                    self.pos += 1;
                }
                return v;
            }
            let start = self.pos;
            while self.pos < self.bytes.len()
                && (self.bytes[self.pos].is_ascii_digit() || self.bytes[self.pos] == b'.')
            {
                self.pos += 1;
            }
            std::str::from_utf8(&self.bytes[start..self.pos])
                .ok()
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
        }
    }

    let mut parser = CalcParser {
        bytes: expanded.as_bytes(),
        pos: 0,
    };
    parser.parse_expr()
}

fn eval_cbs_with_ctx(text: &str, ctx: &mut CbsCtx<'_>) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let Some(close_end) = find_matching_close(text, i + 2) else {
                out.push_str(&text[i..]);
                break;
            };
            let inner = text[i + 2..close_end - 2].trim();
            if inner.starts_with("//") {
                i = close_end;
                continue;
            }

            if let Some(block_kind) = is_block_opener(inner) {
                if let Some((then_body, else_body, next_i)) =
                    extract_block_body(text, close_end, block_kind, matches!(block_kind, "when" | "if"))
                {
                    match block_kind {
                        "puredisplay" | "escape" => {
                            let keep = inner.to_ascii_lowercase().contains("::keep");
                            out.push_str(trim_when_branch(then_body, keep));
                        }
                        "when" | "if" => {
                            let parts = split_top_level_colons(inner);
                            let mut keep = block_kind == "if"
                                && inner.to_ascii_lowercase().starts_with("#if_pure");
                            let mut legacy = block_kind == "if";
                            let mut cond_tokens: Vec<String> = Vec::new();
                            if parts.len() == 1 {
                                // `{{#when condition}}` whitespace form
                                let after_head = inner
                                    .split_once(char::is_whitespace)
                                    .map(|(_, r)| r.trim())
                                    .unwrap_or("");
                                if !after_head.is_empty() {
                                    cond_tokens.push(after_head.to_string());
                                }
                            } else {
                                for tok in &parts[1..] {
                                    let trimmed = tok.trim();
                                    if trimmed.eq_ignore_ascii_case("keep") {
                                        keep = true;
                                    } else if trimmed.eq_ignore_ascii_case("legacy") {
                                        legacy = true;
                                    } else {
                                        cond_tokens.push(trimmed.to_string());
                                    }
                                }
                            }
                            let cond_ok = eval_when_condition(&cond_tokens, ctx);
                            if cond_ok {
                                let chosen = trim_when_branch(then_body, keep || legacy);
                                out.push_str(&eval_cbs_with_ctx(chosen, ctx));
                            } else if !legacy {
                                if let Some(eb) = else_body {
                                    let chosen = trim_when_branch(eb, keep);
                                    out.push_str(&eval_cbs_with_ctx(chosen, ctx));
                                }
                            }
                        }
                        "each" => {
                            let keep = inner.to_ascii_lowercase().contains("::keep");
                            let spec = inner
                                .split_once(char::is_whitespace)
                                .map(|(_, r)| r.trim())
                                .unwrap_or("");
                            let (list_expr, var_name) = spec
                                .rsplit_once(" as ")
                                .map(|(a, b)| (a.trim(), b.trim()))
                                .unwrap_or((spec, ""));
                            let evaluated_list = eval_cbs_with_ctx(list_expr, ctx);
                            let items: Vec<String> =
                                if let Ok(serde_json::Value::Array(arr)) =
                                    serde_json::from_str::<serde_json::Value>(evaluated_list.trim())
                                {
                                    arr.into_iter()
                                        .map(|v| match v {
                                            serde_json::Value::String(s) => s,
                                            other => other.to_string(),
                                        })
                                        .collect()
                                } else if evaluated_list.contains("::") {
                                    evaluated_list
                                        .split("::")
                                        .map(|s| s.trim().to_string())
                                        .filter(|s| !s.is_empty())
                                        .collect()
                                } else {
                                    evaluated_list
                                        .split(',')
                                        .map(|s| s.trim().to_string())
                                        .filter(|s| !s.is_empty())
                                        .collect()
                                };
                            let prev_default = ctx.default_slot.clone();
                            let prev_named = if !var_name.is_empty() {
                                ctx.slots.get(var_name).cloned()
                            } else {
                                None
                            };
                            let body_slice = trim_when_branch(then_body, keep);
                            for item in items {
                                ctx.default_slot = item.clone();
                                if !var_name.is_empty() {
                                    ctx.slots.insert(var_name.to_string(), item);
                                }
                                out.push_str(&eval_cbs_with_ctx(body_slice, ctx));
                            }
                            ctx.default_slot = prev_default;
                            if !var_name.is_empty() {
                                if let Some(v) = prev_named {
                                    ctx.slots.insert(var_name.to_string(), v);
                                } else {
                                    ctx.slots.remove(var_name);
                                }
                            }
                        }
                        _ => {}
                    }
                    i = next_i;
                    continue;
                }
            }

            let lower = inner.to_ascii_lowercase();
            match lower.as_str() {
                "char" => out.push_str(ctx.char_name),
                "user" => out.push_str(ctx.user_name),
                "blank" => {}
                "br" | "newline" => out.push('\n'),
                "slot" => out.push_str(&ctx.default_slot),
                _ => {
                    let parts = split_top_level_colons(inner);
                    if parts.len() >= 2 {
                        let norm = parts[0]
                            .chars()
                            .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
                            .flat_map(|c| c.to_lowercase())
                            .collect::<String>();
                        match norm.as_str() {
                            "getvar" | "var" | "gettempvar" | "tempvar" => {
                                let key = eval_cbs_with_ctx(&parts[1], ctx);
                                if let Some(val) = ctx.vars.get(key.trim()) {
                                    out.push_str(val);
                                }
                            }
                            "getglobalvar" => {
                                let key = eval_cbs_with_ctx(&parts[1], ctx);
                                let k = key.trim();
                                if let Some(stripped) = k.strip_prefix("toggle_") {
                                    if let Some(val) = ctx.toggles.get(stripped) {
                                        out.push_str(val);
                                    } else if let Some(val) = ctx.vars.get(k) {
                                        out.push_str(val);
                                    }
                                } else if let Some(val) = ctx.vars.get(k) {
                                    out.push_str(val);
                                }
                            }
                            "setvar" | "settempvar" => {
                                if parts.len() >= 3 {
                                    let k = eval_cbs_with_ctx(&parts[1], ctx);
                                    let v = eval_cbs_with_ctx(&parts[2..].join("::"), ctx);
                                    ctx.vars.insert(k.trim().to_string(), v.trim().to_string());
                                }
                            }
                            "setdefaultvar" => {
                                if parts.len() >= 3 {
                                    let k = eval_cbs_with_ctx(&parts[1], ctx);
                                    let v = eval_cbs_with_ctx(&parts[2..].join("::"), ctx);
                                    ctx.vars
                                        .entry(k.trim().to_string())
                                        .or_insert_with(|| v.trim().to_string());
                                }
                            }
                            "addvar" => {
                                if parts.len() >= 3 {
                                    let k = eval_cbs_with_ctx(&parts[1], ctx);
                                    let v = eval_cbs_with_ctx(&parts[2], ctx);
                                    let key = k.trim().to_string();
                                    let cur = ctx.vars.get(&key).and_then(|s| to_f64(s)).unwrap_or(0.0);
                                    let delta = to_f64(&v).unwrap_or(0.0);
                                    ctx.vars.insert(key, format_number(cur + delta));
                                }
                            }
                            "slot" => {
                                let key = eval_cbs_with_ctx(&parts[1], ctx);
                                if let Some(v) = ctx.slots.get(key.trim()) {
                                    out.push_str(v);
                                } else {
                                    out.push_str(&ctx.default_slot);
                                }
                            }
                            "equal" => {
                                let a = eval_cbs_with_ctx(&parts[1], ctx);
                                let b = eval_cbs_with_ctx(parts.get(2).map(|s| s.as_str()).unwrap_or(""), ctx);
                                out.push_str(if a.trim() == b.trim() { "1" } else { "0" });
                            }
                            "notequal" => {
                                let a = eval_cbs_with_ctx(&parts[1], ctx);
                                let b = eval_cbs_with_ctx(parts.get(2).map(|s| s.as_str()).unwrap_or(""), ctx);
                                out.push_str(if a.trim() != b.trim() { "1" } else { "0" });
                            }
                            "greater" => {
                                let a = to_f64(&eval_cbs_with_ctx(&parts[1], ctx)).unwrap_or(0.0);
                                let b = to_f64(&eval_cbs_with_ctx(parts.get(2).map(|s| s.as_str()).unwrap_or(""), ctx)).unwrap_or(0.0);
                                out.push_str(if a > b { "1" } else { "0" });
                            }
                            "less" => {
                                let a = to_f64(&eval_cbs_with_ctx(&parts[1], ctx)).unwrap_or(0.0);
                                let b = to_f64(&eval_cbs_with_ctx(parts.get(2).map(|s| s.as_str()).unwrap_or(""), ctx)).unwrap_or(0.0);
                                out.push_str(if a < b { "1" } else { "0" });
                            }
                            "greaterequal" => {
                                let a = to_f64(&eval_cbs_with_ctx(&parts[1], ctx)).unwrap_or(0.0);
                                let b = to_f64(&eval_cbs_with_ctx(parts.get(2).map(|s| s.as_str()).unwrap_or(""), ctx)).unwrap_or(0.0);
                                out.push_str(if a >= b { "1" } else { "0" });
                            }
                            "lessequal" => {
                                let a = to_f64(&eval_cbs_with_ctx(&parts[1], ctx)).unwrap_or(0.0);
                                let b = to_f64(&eval_cbs_with_ctx(parts.get(2).map(|s| s.as_str()).unwrap_or(""), ctx)).unwrap_or(0.0);
                                out.push_str(if a <= b { "1" } else { "0" });
                            }
                            "and" => {
                                let ok = parts[1..].iter().all(|p| is_truthy(&eval_cbs_with_ctx(p, ctx)));
                                out.push_str(if ok { "1" } else { "0" });
                            }
                            "or" => {
                                let ok = parts[1..].iter().any(|p| is_truthy(&eval_cbs_with_ctx(p, ctx)));
                                out.push_str(if ok { "1" } else { "0" });
                            }
                            "not" => {
                                let v = eval_cbs_with_ctx(&parts[1], ctx);
                                out.push_str(if is_truthy(&v) { "0" } else { "1" });
                            }
                            "?" => {
                                let cond = eval_cbs_with_ctx(&parts[1], ctx);
                                let branch = if is_truthy(&cond) {
                                    parts.get(2).map(|s| s.as_str()).unwrap_or("")
                                } else {
                                    parts.get(3).map(|s| s.as_str()).unwrap_or("")
                                };
                                out.push_str(&eval_cbs_with_ctx(branch, ctx));
                            }
                            "calc" => {
                                let expr = eval_cbs_with_ctx(&parts[1..].join("::"), ctx);
                                let val = eval_calc_expr(&expr, ctx.vars);
                                out.push_str(&format_number(val));
                            }
                            "random" | "pick" => {
                                let first = eval_cbs_with_ctx(&parts[1], ctx);
                                out.push_str(&first);
                            }
                            "trim" => {
                                out.push_str(eval_cbs_with_ctx(&parts[1..].join("::"), ctx).trim());
                            }
                            "lower" => {
                                out.push_str(&eval_cbs_with_ctx(&parts[1..].join("::"), ctx).to_lowercase());
                            }
                            "upper" => {
                                out.push_str(&eval_cbs_with_ctx(&parts[1..].join("::"), ctx).to_uppercase());
                            }
                            "replace" if parts.len() >= 4 => {
                                let src = eval_cbs_with_ctx(&parts[1], ctx);
                                let from = eval_cbs_with_ctx(&parts[2], ctx);
                                let to = eval_cbs_with_ctx(&parts[3], ctx);
                                out.push_str(&src.replace(&from, &to));
                            }
                            "asset" => {
                                let name = eval_cbs_with_ctx(&parts[1], ctx);
                                out.push_str(&format!("{{{{raw::{}}}}}", name.trim()));
                            }
                            "raw" | "img" | "image" => {
                                let name = eval_cbs_with_ctx(&parts[1], ctx);
                                out.push_str(&format!("{{{{{}::{}}}}}", norm, name.trim()));
                            }
                            _ => out.push_str(&text[i..close_end]),
                        }
                    } else {
                        out.push_str(&text[i..close_end]);
                    }
                }
            }
            i = close_end;
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn expand_js_replacement(template: &str, caps: &fancy_regex::Captures<'_>) -> String {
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
                    if let Some(m) = caps.get(0) {
                        out.push_str(m.as_str());
                    }
                    i += 2;
                    continue;
                }
                b'<' => {
                    if let Some(end) = template[i + 2..].find('>') {
                        let name = &template[i + 2..i + 2 + end];
                        if let Some(m) = caps.name(name) {
                            out.push_str(m.as_str());
                        }
                        i = i + 2 + end + 1;
                        continue;
                    }
                }
                b'0'..=b'9' => {
                    let mut idx_val = (next - b'0') as usize;
                    let mut consumed = 2usize;
                    if i + 2 < len && bytes[i + 2].is_ascii_digit() {
                        let two = idx_val * 10 + (bytes[i + 2] - b'0') as usize;
                        if two < caps.len() {
                            idx_val = two;
                            consumed = 3;
                        }
                    }
                    if idx_val < caps.len() {
                        if let Some(m) = caps.get(idx_val) {
                            out.push_str(m.as_str());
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

pub fn replace_all_js_style(re: &fancy_regex::Regex, text: &str, replacement: &str) -> String {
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
        out.push_str(&expand_js_replacement(replacement, &caps));
        last_end = m.end();
    }
    out.push_str(&text[last_end..]);
    out
}

pub fn simulate_workspace(workspace_dir: &Path, req: &SimulateRequest) -> Result<SimulateResult> {
    let doc = load_workspace(workspace_dir)?;
    Ok(simulate_document(&doc, req))
}

pub fn simulate_document(doc: &WorkspaceDocument, req: &SimulateRequest) -> SimulateResult {
    let mut vars = parse_default_vars(&doc.variables);
    for (k, v) in &req.variables {
        vars.insert(k.clone(), v.clone());
    }

    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in &req.toggles {
        toggles.insert(k.clone(), v.clone());
    }

    let mut active_lore: Vec<ActivatedLore> = Vec::new();
    let lore_sorted: Vec<&LorebookItem> = {
        let mut v: Vec<&LorebookItem> = doc
            .lorebook
            .iter()
            .filter(|l| l.mode != "folder")
            .collect();
        v.sort_by_key(|l| l.insert_order);
        v
    };

    for lore in lore_sorted {
        let reason = if lore.always_active || lore.mode == "constant" {
            Some("alwaysActive".to_string())
        } else if let Some(primary) = match_lore_keys(&req.message, &lore.keys, lore.use_regex) {
            if lore.selective && !lore.secondary_keys.trim().is_empty() {
                match_lore_keys(&req.message, &lore.secondary_keys, lore.use_regex)
                    .map(|sec| format!("{primary} + {sec}"))
            } else {
                Some(primary)
            }
        } else {
            None
        };

        if let Some(reason) = reason {
            let mut ctx = CbsCtx {
                char_name: &doc.manifest.name,
                user_name: &req.user_name,
                vars: &mut vars,
                toggles: &toggles,
                slots: BTreeMap::new(),
                default_slot: String::new(),
            };
            let evaluated = eval_cbs_with_ctx(&lore.content, &mut ctx);
            active_lore.push(ActivatedLore {
                comment: lore.comment.clone(),
                file_path: lore.file_path.clone(),
                insert_order: lore.insert_order,
                reason,
                estimated_tokens: estimate_tokens(&evaluated),
            });
        }
    }

    let before_text = req.input_text.clone().unwrap_or_else(|| {
        if !doc.first_message.is_empty() {
            doc.first_message.clone()
        } else {
            req.message.clone()
        }
    });

    let after_cbs = {
        let mut ctx = CbsCtx {
            char_name: &doc.manifest.name,
            user_name: &req.user_name,
            vars: &mut vars,
            toggles: &toggles,
            slots: BTreeMap::new(),
            default_slot: String::new(),
        };
        eval_cbs_with_ctx(&before_text, &mut ctx)
    };

    let mut current = after_cbs.clone();
    let mut applied_regex = Vec::new();
    let target_mode = req.mode.to_ascii_lowercase();

    for rule in &doc.regex_scripts {
        if rule.regex_type.to_ascii_lowercase() != target_mode || rule.in_pattern.is_empty() {
            continue;
        }
        if let Ok(re) = compile_fancy_regex(&rule.in_pattern, &rule.flag) {
            let replaced = replace_all_js_style(&re, &current, &rule.out_pattern);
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

    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&current) + lore_tokens;

    SimulateResult {
        active_lore,
        before_text,
        after_cbs,
        after_regex: current,
        applied_regex,
        resolved_variables: vars,
        estimated_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{ArtifactKind, RegexItem, WorkspaceManifest};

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
    fn fancy_regex_supports_lookahead_and_js_capture_replacement() {
        let doc = WorkspaceDocument {
            workspace_dir: String::new(),
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "Ui".into(),
                ..Default::default()
            },
            first_message: "HP: 42!".into(),
            regex_scripts: vec![RegexItem {
                comment: "wrap hp".into(),
                regex_type: "editdisplay".into(),
                flag: "g".into(),
                able_flag: true,
                in_pattern: r"(\d+)(?=!)".into(),
                out_pattern: "<b>$1pt</b>".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let res = simulate_document(&doc, &SimulateRequest::default());
        assert_eq!(res.after_regex, "HP: <b>42pt</b>!");
        assert_eq!(res.applied_regex, vec!["wrap hp".to_string()]);
    }
}
