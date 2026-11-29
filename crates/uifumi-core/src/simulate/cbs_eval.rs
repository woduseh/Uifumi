use crate::cbs::{
    normalize_fn, parse_cbs_cst, segment_is_plain_ident, CbsNode, MacroSegment,
};
use std::collections::BTreeMap;

pub(crate) struct CbsCtx<'a> {
    pub char_name: &'a str,
    pub user_name: &'a str,
    pub vars: &'a mut BTreeMap<String, String>,
    pub temp_vars: &'a mut BTreeMap<String, String>,
    pub toggles: &'a BTreeMap<String, String>,
    pub slots: BTreeMap<String, String>,
    pub default_slot: String,
}

fn is_truthy(val: &str) -> bool {
    let t = val.trim().to_ascii_lowercase();
    t == "1" || t == "true"
}

fn to_f64(val: &str) -> Option<f64> {
    val.trim().parse::<f64>().ok()
}

pub(crate) fn format_number(n: f64) -> String {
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

fn lookup_toggle<'a>(ctx: &'a CbsCtx<'_>, key: &str) -> &'a str {
    ctx.toggles
        .get(key)
        .or_else(|| ctx.vars.get(&format!("toggle_{key}")))
        .map(|s| s.as_str())
        .unwrap_or("")
}

fn eval_segments_joined_refs(
    text: &str,
    segs: &[&MacroSegment],
    ctx: &mut CbsCtx<'_>,
) -> String {
    segs.iter()
        .map(|s| eval_segment(text, s, ctx))
        .collect::<Vec<_>>()
        .join("::")
}

fn eval_when_segments(text: &str, segs: &[&MacroSegment], ctx: &mut CbsCtx<'_>) -> bool {
    if segs.is_empty() {
        return false;
    }

    for (idx, seg) in segs.iter().enumerate() {
        if idx > 0
            && idx + 1 < segs.len()
            && segment_is_plain_ident(seg)
            && seg.span.slice(text).trim().eq_ignore_ascii_case("or")
        {
            return eval_when_segments(text, &segs[..idx], ctx)
                || eval_when_segments(text, &segs[idx + 1..], ctx);
        }
    }
    for (idx, seg) in segs.iter().enumerate() {
        if idx > 0
            && idx + 1 < segs.len()
            && segment_is_plain_ident(seg)
            && seg.span.slice(text).trim().eq_ignore_ascii_case("and")
        {
            return eval_when_segments(text, &segs[..idx], ctx)
                && eval_when_segments(text, &segs[idx + 1..], ctx);
        }
    }

    if segment_is_plain_ident(segs[0]) {
        let first_tok = segs[0].span.slice(text).trim();
        if first_tok.eq_ignore_ascii_case("not") {
            return !eval_when_segments(text, &segs[1..], ctx);
        }
        if first_tok.eq_ignore_ascii_case("var") && segs.len() >= 2 {
            let key = eval_segment(text, segs[1], ctx);
            let val = ctx.vars.get(key.trim()).map(|s| s.as_str()).unwrap_or("");
            return is_truthy(val);
        }
        if first_tok.eq_ignore_ascii_case("toggle") && segs.len() >= 2 {
            let key = eval_segment(text, segs[1], ctx);
            return is_truthy(lookup_toggle(ctx, key.trim()));
        }
    }

    if segs.len() >= 3 && segment_is_plain_ident(segs[1]) {
        let op = segs[1].span.slice(text).trim().to_ascii_lowercase();
        if matches!(
            op.as_str(),
            "is" | "==" | "isnot" | "!=" | ">" | "<" | ">=" | "<=" | "vis" | "visnot" | "tis"
                | "tisnot"
        ) {
            let lhs_raw = eval_segment(text, segs[0], ctx);
            let rhs_raw = eval_segments_joined_refs(text, &segs[2..], ctx);
            let lhs = lhs_raw.trim();
            let rhs = rhs_raw.trim();
            return match op.as_str() {
                "is" | "==" => lhs == rhs,
                "isnot" | "!=" => lhs != rhs,
                ">" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a > b,
                    _ => lhs > rhs,
                },
                "<" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a < b,
                    _ => lhs < rhs,
                },
                ">=" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a >= b,
                    _ => lhs >= rhs,
                },
                "<=" => match (to_f64(lhs), to_f64(rhs)) {
                    (Some(a), Some(b)) => a <= b,
                    _ => lhs <= rhs,
                },
                "vis" => ctx.vars.get(lhs).map(|s| s.trim()).unwrap_or("") == rhs,
                "visnot" => ctx.vars.get(lhs).map(|s| s.trim()).unwrap_or("") != rhs,
                "tis" => lookup_toggle(ctx, lhs).trim() == rhs,
                "tisnot" => lookup_toggle(ctx, lhs).trim() != rhs,
                _ => unreachable!(),
            };
        }
    }

    let evaluated = eval_segments_joined_refs(text, segs, ctx);
    eval_single_comparison(&evaluated).unwrap_or_else(|| is_truthy(&evaluated))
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

fn eval_branch_nodes(
    text: &str,
    nodes: &[CbsNode],
    keep: bool,
    ctx: &mut CbsCtx<'_>,
    out: &mut String,
) {
    if nodes.is_empty() {
        return;
    }
    if keep {
        for node in nodes {
            eval_single_node(text, node, ctx, out);
        }
        return;
    }
    if nodes.len() == 1 {
        if let CbsNode::Text { span } = &nodes[0] {
            out.push_str(trim_when_branch(span.slice(text), false));
        } else {
            eval_single_node(text, &nodes[0], ctx, out);
        }
        return;
    }
    match &nodes[0] {
        CbsNode::Text { span } => {
            let s = span.slice(text);
            out.push_str(s.strip_prefix('\n').unwrap_or(s));
        }
        other => eval_single_node(text, other, ctx, out),
    }
    for node in &nodes[1..nodes.len() - 1] {
        eval_single_node(text, node, ctx, out);
    }
    match &nodes[nodes.len() - 1] {
        CbsNode::Text { span } => {
            let s = span.slice(text);
            out.push_str(s.strip_suffix('\n').unwrap_or(s));
        }
        other => eval_single_node(text, other, ctx, out),
    }
}

fn eval_single_node(text: &str, node: &CbsNode, ctx: &mut CbsCtx<'_>, out: &mut String) {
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
            then_body,
            then_span,
            else_body,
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
                return;
            }
            let inner = open_inner_span.slice(text).trim();
            match kind.as_str() {
                "puredisplay" | "escape" => {
                    let keep = inner.to_ascii_lowercase().contains("::keep");
                    out.push_str(trim_when_branch(then_span.slice(text), keep));
                }
                "when" | "if" => {
                    let mut keep =
                        kind == "if" && inner.to_ascii_lowercase().starts_with("#if_pure");
                    let mut legacy = kind == "if";
                    let cond_ok = if header_segments.len() <= 1 {
                        let after_head = inner
                            .split_once(char::is_whitespace)
                            .map(|(_, r)| r.trim())
                            .unwrap_or("");
                        if after_head.is_empty() {
                            false
                        } else {
                            let evaluated = eval_cbs_with_ctx(after_head, ctx);
                            eval_single_comparison(&evaluated)
                                .unwrap_or_else(|| is_truthy(&evaluated))
                        }
                    } else {
                        let mut cond_segs: Vec<&MacroSegment> =
                            Vec::with_capacity(header_segments.len() - 1);
                        for seg in &header_segments[1..] {
                            if segment_is_plain_ident(seg) {
                                let trimmed = seg.span.slice(text).trim();
                                if trimmed.eq_ignore_ascii_case("keep") {
                                    keep = true;
                                    continue;
                                }
                                if trimmed.eq_ignore_ascii_case("legacy") {
                                    legacy = true;
                                    continue;
                                }
                            }
                            cond_segs.push(seg);
                        }
                        eval_when_segments(text, &cond_segs, ctx)
                    };
                    if cond_ok {
                        eval_branch_nodes(text, then_body, keep || legacy, ctx, out);
                    } else if !legacy {
                        if let Some(eb_nodes) = else_body {
                            eval_branch_nodes(text, eb_nodes, keep, ctx, out);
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
                    for item in items {
                        ctx.default_slot = item.clone();
                        if !var_name.is_empty() {
                            ctx.slots.insert(var_name.to_string(), item);
                        }
                        eval_branch_nodes(text, then_body, keep, ctx, out);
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
                return;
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
                        "getvar" | "var" => {
                            let key = eval_segment(text, &segments[1], ctx);
                            if let Some(val) = ctx.vars.get(key.trim()) {
                                out.push_str(val);
                            }
                        }
                        "gettempvar" | "tempvar" => {
                            let key = eval_segment(text, &segments[1], ctx);
                            if let Some(val) = ctx.temp_vars.get(key.trim()) {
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
                        "setvar" if segments.len() >= 3 => {
                            let k = eval_segment(text, &segments[1], ctx);
                            let v = eval_segments_joined(text, &segments[2..], ctx);
                            ctx.vars.insert(k.trim().to_string(), v.trim().to_string());
                        }
                        "settempvar" if segments.len() >= 3 => {
                            let k = eval_segment(text, &segments[1], ctx);
                            let v = eval_segments_joined(text, &segments[2..], ctx);
                            ctx.temp_vars
                                .insert(k.trim().to_string(), v.trim().to_string());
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
                            let cur = ctx.vars.get(&key).and_then(|s| to_f64(s)).unwrap_or(0.0);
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
                            out.push_str(eval_segments_joined(text, &segments[1..], ctx).trim());
                        }
                        "lower" => {
                            out.push_str(
                                &eval_segments_joined(text, &segments[1..], ctx).to_lowercase(),
                            );
                        }
                        "upper" => {
                            out.push_str(
                                &eval_segments_joined(text, &segments[1..], ctx).to_uppercase(),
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

fn eval_cbs_nodes(text: &str, nodes: &[CbsNode], ctx: &mut CbsCtx<'_>) -> String {
    let mut out = String::new();
    for node in nodes {
        eval_single_node(text, node, ctx, &mut out);
    }
    out
}

fn eval_cbs_with_ctx(text: &str, ctx: &mut CbsCtx<'_>) -> String {
    let nodes = parse_cbs_cst(text);
    eval_cbs_nodes(text, &nodes, ctx)
}

pub(crate) fn eval_cbs_text_with_temp(
    text: &str,
    char_name: &str,
    user_name: &str,
    vars: &mut BTreeMap<String, String>,
    temp_vars: &mut BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> String {
    let mut ctx = CbsCtx {
        char_name,
        user_name,
        vars,
        temp_vars,
        toggles,
        slots: BTreeMap::new(),
        default_slot: String::new(),
    };
    eval_cbs_with_ctx(text, &mut ctx)
}

pub fn eval_cbs_text(
    text: &str,
    char_name: &str,
    user_name: &str,
    vars: &mut BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> String {
    let mut temp_vars = BTreeMap::new();
    eval_cbs_text_with_temp(text, char_name, user_name, vars, &mut temp_vars, toggles)
}
