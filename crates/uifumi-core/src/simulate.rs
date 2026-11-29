use crate::{
    cbs::{normalize_fn, parse_cbs_cst, CbsNode, MacroSegment},
    lua_eval::{run_sandboxed_lua, TriggerTrace},
    workspace::{load_workspace, LorebookItem, RegexItem, WorkspaceDocument},
    Result,
};
use fancy_regex::RegexBuilder as FancyRegexBuilder;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

fn default_true() -> bool {
    true
}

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
    #[serde(default = "default_true")]
    pub run_lua: bool,
    #[serde(default)]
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
    pub after_lua: String,
    pub after_cbs: String,
    pub after_regex: String,
    pub applied_regex: Vec<String>,
    pub lua_logs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lua_error: Option<String>,
    #[serde(default)]
    pub trigger_traces: Vec<TriggerTrace>,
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

fn compile_fancy_regex(pattern: &str, flag: &str) -> std::result::Result<fancy_regex::Regex, String> {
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
    FancyRegexBuilder::new(&full)
        .backtrack_limit(250_000)
        .build()
        .map_err(|e| e.to_string())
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

fn trim_when_branch(s: &str, keep: bool) -> &str {
    if keep {
        return s;
    }
    let s = s.strip_prefix('\n').unwrap_or(s);
    s.strip_suffix('\n').unwrap_or(s)
}

fn eval_single_comparison(expr: &str) -> Option<bool> {
    for (op, cmp_fn) in [
        (
            ">=",
            (|a: &str, b: &str| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x >= y,
                _ => a >= b,
            }) as fn(&str, &str) -> bool,
        ),
        (
            "<=",
            (|a, b| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x <= y,
                _ => a <= b,
            }) as fn(&str, &str) -> bool,
        ),
        ("!=", (|a, b| a.trim() != b.trim()) as fn(&str, &str) -> bool),
        ("==", (|a, b| a.trim() == b.trim()) as fn(&str, &str) -> bool),
        (
            ">",
            (|a, b| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x > y,
                _ => a > b,
            }) as fn(&str, &str) -> bool,
        ),
        (
            "<",
            (|a, b| match (to_f64(a), to_f64(b)) {
                (Some(x), Some(y)) => x < y,
                _ => a < b,
            }) as fn(&str, &str) -> bool,
        ),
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

    for (idx, tok) in tokens.iter().enumerate() {
        if tok.eq_ignore_ascii_case("or") && idx > 0 && idx + 1 < tokens.len() {
            return eval_when_condition(&tokens[..idx], ctx)
                || eval_when_condition(&tokens[idx + 1..], ctx);
        }
    }
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.eq_ignore_ascii_case("and") && idx > 0 && idx + 1 < tokens.len() {
            return eval_when_condition(&tokens[..idx], ctx)
                && eval_when_condition(&tokens[idx + 1..], ctx);
        }
    }

    if tokens[0].eq_ignore_ascii_case("not") {
        return !eval_when_condition(&tokens[1..], ctx);
    }

    if tokens[0].eq_ignore_ascii_case("var") && tokens.len() >= 2 {
        let key = eval_cbs_with_ctx(&tokens[1], ctx);
        let val = ctx.vars.get(key.trim()).map(|s| s.as_str()).unwrap_or("");
        return is_truthy(val);
    }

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

    if tokens.len() >= 3 {
        let op = tokens[1].trim().to_ascii_lowercase();
        let lhs_raw = eval_cbs_with_ctx(&tokens[0], ctx);
        let rhs_raw = eval_cbs_with_ctx(&tokens[2..].join("::"), ctx);
        let lhs = lhs_raw.trim();
        let rhs = rhs_raw.trim();
        match op.as_str() {
            "is" | "==" => return lhs == rhs,
            "isnot" | "!=" => return lhs != rhs,
            ">" => {
                return match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a > b,
                    _ => lhs > rhs,
                }
            }
            "<" => {
                return match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a < b,
                    _ => lhs < rhs,
                }
            }
            ">=" => {
                return match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a >= b,
                    _ => lhs >= rhs,
                }
            }
            "<=" => {
                return match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a <= b,
                    _ => lhs <= rhs,
                }
            }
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

    let evaluated = eval_cbs_with_ctx(&tokens.join("::"), ctx);
    if let Some(cmp) = eval_single_comparison(&evaluated) {
        return cmp;
    }
    is_truthy(&evaluated)
}

fn eval_calc_expr(expr: &str, vars: &BTreeMap<String, String>) -> f64 {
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
                let val = vars.get(&name).and_then(|s| to_f64(s)).unwrap_or(0.0);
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

fn eval_segment(text: &str, seg: &MacroSegment, ctx: &mut CbsCtx<'_>) -> String {
    eval_cbs_nodes(text, &seg.nodes, ctx)
}

fn eval_segments_joined(text: &str, segs: &[MacroSegment], ctx: &mut CbsCtx<'_>) -> String {
    segs.iter()
        .map(|s| eval_segment(text, s, ctx))
        .collect::<Vec<_>>()
        .join("::")
}

fn eval_cbs_nodes(text: &str, nodes: &[CbsNode], ctx: &mut CbsCtx<'_>) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            CbsNode::Text { span } => out.push_str(span.slice(text)),
            CbsNode::Comment { .. } => {}
            CbsNode::StrayCloser { span, .. } | CbsNode::StrayElse { span } => {
                out.push_str(span.slice(text));
            }
            CbsNode::Block {
                kind,
                open_span,
                open_inner_span,
                header_segments,
                then_span,
                else_body_span,
                close_span,
                ..
            } => {
                if close_span.is_none() {
                    out.push_str(open_span.slice(text));
                    out.push_str(then_span.slice(text));
                    if let Some(eb) = else_body_span {
                        out.push_str(eb.slice(text));
                    }
                    continue;
                }
                let inner = open_inner_span.slice(text).trim();
                let then_body = then_span.slice(text);
                match kind.as_str() {
                    "puredisplay" | "escape" => {
                        let keep = inner.to_ascii_lowercase().contains("::keep");
                        out.push_str(trim_when_branch(then_body, keep));
                    }
                    "when" | "if" => {
                        let mut keep =
                            kind == "if" && inner.to_ascii_lowercase().starts_with("#if_pure");
                        let mut legacy = kind == "if";
                        let mut cond_tokens: Vec<String> = Vec::new();
                        if header_segments.len() <= 1 {
                            let after_head = inner
                                .split_once(char::is_whitespace)
                                .map(|(_, r)| r.trim())
                                .unwrap_or("");
                            if !after_head.is_empty() {
                                cond_tokens.push(after_head.to_string());
                            }
                        } else {
                            for seg in &header_segments[1..] {
                                let trimmed = seg.span.slice(text).trim();
                                if trimmed.eq_ignore_ascii_case("keep") {
                                    keep = true;
                                } else if trimmed.eq_ignore_ascii_case("legacy") {
                                    legacy = true;
                                } else {
                                    cond_tokens.push(trimmed.to_string());
                                }
                            }
                        }
                        if eval_when_condition(&cond_tokens, ctx) {
                            let chosen = trim_when_branch(then_body, keep || legacy);
                            out.push_str(&eval_cbs_with_ctx(chosen, ctx));
                        } else if !legacy {
                            if let Some(eb_sp) = else_body_span {
                                let chosen = trim_when_branch(eb_sp.slice(text), keep);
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
            }
            CbsNode::Macro {
                span,
                inner_span,
                segments,
                closed,
            } => {
                if !closed {
                    out.push_str(span.slice(text));
                    continue;
                }
                let inner = inner_span.slice(text).trim();
                let lower = inner.to_ascii_lowercase();
                match lower.as_str() {
                    "char" => out.push_str(ctx.char_name),
                    "user" => out.push_str(ctx.user_name),
                    "blank" => {}
                    "br" | "newline" => out.push('\n'),
                    "slot" => out.push_str(&ctx.default_slot),
                    _ if segments.len() >= 2 => {
                        let norm = normalize_fn(segments[0].span.slice(text));
                        match norm.as_str() {
                            "getvar" | "var" | "gettempvar" | "tempvar" => {
                                let key = eval_segment(text, &segments[1], ctx);
                                if let Some(val) = ctx.vars.get(key.trim()) {
                                    out.push_str(val);
                                }
                            }
                            "getglobalvar" => {
                                let key = eval_segment(text, &segments[1], ctx);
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
                            "setvar" | "settempvar" if segments.len() >= 3 => {
                                let k = eval_segment(text, &segments[1], ctx);
                                let v = eval_segments_joined(text, &segments[2..], ctx);
                                ctx.vars.insert(k.trim().to_string(), v.trim().to_string());
                            }
                            "setdefaultvar" if segments.len() >= 3 => {
                                let k = eval_segment(text, &segments[1], ctx);
                                let v = eval_segments_joined(text, &segments[2..], ctx);
                                ctx.vars
                                    .entry(k.trim().to_string())
                                    .or_insert_with(|| v.trim().to_string());
                            }
                            "addvar" if segments.len() >= 3 => {
                                let k = eval_segment(text, &segments[1], ctx);
                                let v = eval_segment(text, &segments[2], ctx);
                                let key = k.trim().to_string();
                                let cur =
                                    ctx.vars.get(&key).and_then(|s| to_f64(s)).unwrap_or(0.0);
                                let delta = to_f64(&v).unwrap_or(0.0);
                                ctx.vars.insert(key, format_number(cur + delta));
                            }
                            "slot" => {
                                let key = eval_segment(text, &segments[1], ctx);
                                if let Some(v) = ctx.slots.get(key.trim()) {
                                    out.push_str(v);
                                } else {
                                    out.push_str(&ctx.default_slot);
                                }
                            }
                            "equal" => {
                                let a = eval_segment(text, &segments[1], ctx);
                                let b = segments
                                    .get(2)
                                    .map(|s| eval_segment(text, s, ctx))
                                    .unwrap_or_default();
                                out.push_str(if a.trim() == b.trim() { "1" } else { "0" });
                            }
                            "notequal" => {
                                let a = eval_segment(text, &segments[1], ctx);
                                let b = segments
                                    .get(2)
                                    .map(|s| eval_segment(text, s, ctx))
                                    .unwrap_or_default();
                                out.push_str(if a.trim() != b.trim() { "1" } else { "0" });
                            }
                            "greater" => {
                                let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                                let b = segments
                                    .get(2)
                                    .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                                    .unwrap_or(0.0);
                                out.push_str(if a > b { "1" } else { "0" });
                            }
                            "less" => {
                                let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                                let b = segments
                                    .get(2)
                                    .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                                    .unwrap_or(0.0);
                                out.push_str(if a < b { "1" } else { "0" });
                            }
                            "greaterequal" => {
                                let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                                let b = segments
                                    .get(2)
                                    .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                                    .unwrap_or(0.0);
                                out.push_str(if a >= b { "1" } else { "0" });
                            }
                            "lessequal" => {
                                let a = to_f64(&eval_segment(text, &segments[1], ctx)).unwrap_or(0.0);
                                let b = segments
                                    .get(2)
                                    .and_then(|s| to_f64(&eval_segment(text, s, ctx)))
                                    .unwrap_or(0.0);
                                out.push_str(if a <= b { "1" } else { "0" });
                            }
                            "and" => {
                                let ok = segments[1..]
                                    .iter()
                                    .all(|s| is_truthy(&eval_segment(text, s, ctx)));
                                out.push_str(if ok { "1" } else { "0" });
                            }
                            "or" => {
                                let ok = segments[1..]
                                    .iter()
                                    .any(|s| is_truthy(&eval_segment(text, s, ctx)));
                                out.push_str(if ok { "1" } else { "0" });
                            }
                            "not" => {
                                let v = eval_segment(text, &segments[1], ctx);
                                out.push_str(if is_truthy(&v) { "0" } else { "1" });
                            }
                            "?" => {
                                let cond = eval_segment(text, &segments[1], ctx);
                                let chosen = if is_truthy(&cond) {
                                    segments.get(2)
                                } else {
                                    segments.get(3)
                                };
                                if let Some(s) = chosen {
                                    out.push_str(&eval_segment(text, s, ctx));
                                }
                            }
                            "calc" => {
                                let expr = eval_segments_joined(text, &segments[1..], ctx);
                                let val = eval_calc_expr(&expr, ctx.vars);
                                out.push_str(&format_number(val));
                            }
                            "random" | "pick" => {
                                let first = eval_segment(text, &segments[1], ctx);
                                out.push_str(&first);
                            }
                            "trim" => {
                                out.push_str(
                                    eval_segments_joined(text, &segments[1..], ctx).trim(),
                                );
                            }
                            "lower" => {
                                out.push_str(
                                    &eval_segments_joined(text, &segments[1..], ctx)
                                        .to_lowercase(),
                                );
                            }
                            "upper" => {
                                out.push_str(
                                    &eval_segments_joined(text, &segments[1..], ctx)
                                        .to_uppercase(),
                                );
                            }
                            "replace" if segments.len() >= 4 => {
                                let src = eval_segment(text, &segments[1], ctx);
                                let from = eval_segment(text, &segments[2], ctx);
                                let to = eval_segment(text, &segments[3], ctx);
                                out.push_str(&src.replace(&from, &to));
                            }
                            "asset" => {
                                let name = eval_segment(text, &segments[1], ctx);
                                out.push_str(&format!("{{{{raw::{}}}}}", name.trim()));
                            }
                            "raw" | "img" | "image" => {
                                let name = eval_segment(text, &segments[1], ctx);
                                out.push_str(&format!("{{{{{}::{}}}}}", norm, name.trim()));
                            }
                            _ => out.push_str(span.slice(text)),
                        }
                    }
                    _ => out.push_str(span.slice(text)),
                }
            }
        }
    }
    out
}

fn eval_cbs_with_ctx(text: &str, ctx: &mut CbsCtx<'_>) -> String {
    let nodes = parse_cbs_cst(text);
    eval_cbs_nodes(text, &nodes, ctx)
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

pub fn eval_cbs_text(
    text: &str,
    char_name: &str,
    user_name: &str,
    vars: &mut BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> String {
    let mut ctx = CbsCtx {
        char_name,
        user_name,
        vars,
        toggles,
        slots: BTreeMap::new(),
        default_slot: String::new(),
    };
    eval_cbs_with_ctx(text, &mut ctx)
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
    let mut toggles = parse_default_toggles(&doc.toggles);
    for (k, v) in toggle_overrides {
        toggles.insert(k.clone(), v.clone());
    }

    let first_pass = eval_cbs_text(sample_text, &doc.manifest.name, user_name, &mut vars, &toggles);
    if rule.in_pattern.is_empty() {
        return Ok(first_pass);
    }
    let effective_flag = if rule.able_flag {
        rule.flag.as_str()
    } else {
        "g"
    };
    let re = compile_fancy_regex(&rule.in_pattern, effective_flag)
        .map_err(|e| format!("정규식 오류: {e}"))?;
    let replaced = replace_all_js_style(&re, &first_pass, &rule.out_pattern);
    Ok(eval_cbs_text(
        &replaced,
        &doc.manifest.name,
        user_name,
        &mut vars,
        &toggles,
    ))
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

    let before_text = req.input_text.clone().unwrap_or_else(|| {
        if !doc.first_message.is_empty() {
            doc.first_message.clone()
        } else {
            req.message.clone()
        }
    });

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
            let evaluated = eval_cbs_text(
                &lore.content,
                &doc.manifest.name,
                &req.user_name,
                &mut vars,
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

    let after_cbs = eval_cbs_text(
        &after_lua,
        &doc.manifest.name,
        &req.user_name,
        &mut vars,
        &toggles,
    );

    let mut current = after_cbs.clone();
    let mut applied_regex = Vec::new();
    let target_mode = req.mode.to_ascii_lowercase();

    for rule in &doc.regex_scripts {
        let rtype = rule.regex_type.to_ascii_lowercase();
        if rtype == "disabled" || rtype != target_mode || rule.in_pattern.is_empty() {
            continue;
        }
        let eff_flag = if rule.able_flag {
            rule.flag.as_str()
        } else {
            "g"
        };
        if let Ok(re) = compile_fancy_regex(&rule.in_pattern, eff_flag) {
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

    let after_regex = if !applied_regex.is_empty() && current.contains("{{") {
        eval_cbs_text(
            &current,
            &doc.manifest.name,
            &req.user_name,
            &mut vars,
            &toggles,
        )
    } else {
        current
    };

    let lore_tokens: usize = active_lore.iter().map(|l| l.estimated_tokens).sum();
    let estimated_tokens = estimate_tokens(&after_regex) + lore_tokens;

    SimulateResult {
        active_lore,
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
        assert_eq!(res.resolved_variables.get("hp").map(String::as_str), Some("90"));
    }
}
