use full_moon::{
    ast::{
        Assignment, BinOp, Call, Expression, FunctionArgs, FunctionCall, FunctionDeclaration,
        Index, Prefix, Suffix, Var,
    },
    visitors::Visitor,
};
use regex::{Captures, Regex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaVarHit {
    pub fn_name: String,
    pub raw_key: String,
    pub effective_var: String,
    pub scope: &'static str,
    pub access: &'static str,
    pub line: usize,
    pub token_start: usize,
    pub token_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaSyntaxError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

pub fn lua_error_location(err: &full_moon::Error) -> LuaSyntaxError {
    let (start, _) = err.range();
    LuaSyntaxError {
        line: start.line().max(1),
        column: start.character().max(1),
        message: err.to_string(),
    }
}

fn classify_call(fn_name: &str, raw_key: &str) -> Option<(String, &'static str, &'static str)> {
    match fn_name {
        "getChatVar" => Some((raw_key.to_string(), "chat", "read")),
        "setChatVar" | "setChatVarChanged" => Some((raw_key.to_string(), "chat", "write")),
        "getGlobalVar" => Some((raw_key.to_string(), "global", "read")),
        "getState" => Some((format!("__{raw_key}"), "chat", "read")),
        "setState" | "setStateChanged" => Some((format!("__{raw_key}"), "chat", "write")),
        _ => None,
    }
}

fn unquote_lua_literal(raw_slice: &str) -> Option<(String, &'static str, &'static str)> {
    if raw_slice.len() >= 2 && raw_slice.starts_with('\'') && raw_slice.ends_with('\'') {
        return Some((raw_slice[1..raw_slice.len() - 1].to_string(), "'", "'"));
    }
    if raw_slice.len() >= 2 && raw_slice.starts_with('"') && raw_slice.ends_with('"') {
        return Some((raw_slice[1..raw_slice.len() - 1].to_string(), "\"", "\""));
    }
    if raw_slice.len() >= 4 && raw_slice.starts_with("[[") && raw_slice.ends_with("]]") {
        return Some((raw_slice[2..raw_slice.len() - 2].to_string(), "[[", "]]"));
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaVarWritePattern {
    pub scope: &'static str,
    pub starts_with_lit: bool,
    pub ends_with_lit: bool,
    pub literals: Vec<String>,
}

impl LuaVarWritePattern {
    pub fn matches(&self, var_name: &str) -> bool {
        if self.literals.is_empty() {
            return false;
        }
        let mut rem = var_name;
        let mut start_idx = 0usize;
        let mut end_idx = self.literals.len();

        if self.starts_with_lit {
            let first = &self.literals[0];
            let Some(stripped) = rem.strip_prefix(first.as_str()) else {
                return false;
            };
            rem = stripped;
            start_idx = 1;
            if end_idx == 1 {
                return !self.ends_with_lit || rem.is_empty();
            }
        }

        if self.ends_with_lit && end_idx > start_idx {
            let last = &self.literals[end_idx - 1];
            let Some(stripped) = rem.strip_suffix(last.as_str()) else {
                return false;
            };
            rem = stripped;
            end_idx -= 1;
        }

        for mid in &self.literals[start_idx..end_idx] {
            let Some(pos) = rem.find(mid.as_str()) else {
                return false;
            };
            rem = &rem[pos + mid.len()..];
        }
        true
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LuaAnalysisReport {
    pub hits: Vec<LuaVarHit>,
    pub dynamic_writes: Vec<LuaVarWritePattern>,
}

enum ConcatPart {
    Lit(String),
    Dyn,
}

fn collect_concat_parts(source: &str, expr: &Expression, parts: &mut Vec<ConcatPart>) {
    match expr {
        Expression::Parentheses { expression, .. } => {
            collect_concat_parts(source, expression, parts);
        }
        Expression::BinaryOperator {
            lhs,
            binop: BinOp::TwoDots(_),
            rhs,
        } => {
            collect_concat_parts(source, lhs, parts);
            collect_concat_parts(source, rhs, parts);
        }
        Expression::String(str_tok) => {
            let tok = str_tok.token();
            let start = tok.start_position().bytes();
            let end = tok.end_position().bytes();
            if start < end && end <= source.len() {
                if let Some((lit, _, _)) = unquote_lua_literal(&source[start..end]) {
                    if !lit.is_empty() {
                        if let Some(ConcatPart::Lit(prev)) = parts.last_mut() {
                            prev.push_str(&lit);
                        } else {
                            parts.push(ConcatPart::Lit(lit));
                        }
                    }
                    return;
                }
            }
            if !matches!(parts.last(), Some(ConcatPart::Dyn)) {
                parts.push(ConcatPart::Dyn);
            }
        }
        _ => {
            if !matches!(parts.last(), Some(ConcatPart::Dyn)) {
                parts.push(ConcatPart::Dyn);
            }
        }
    }
}

fn extract_dynamic_write_pattern(
    source: &str,
    fn_name: &str,
    expr: &Expression,
) -> Option<LuaVarWritePattern> {
    let is_state = match fn_name {
        "setChatVar" | "setChatVarChanged" => false,
        "setState" | "setStateChanged" => true,
        _ => return None,
    };
    if matches!(expr, Expression::String(_)) {
        return None;
    }

    let mut parts = Vec::new();
    collect_concat_parts(source, expr, &mut parts);
    if parts.is_empty() {
        return None;
    }

    let raw_lit_len: usize = parts
        .iter()
        .map(|p| match p {
            ConcatPart::Lit(s) => s.len(),
            ConcatPart::Dyn => 0,
        })
        .sum();
    if raw_lit_len < 2 {
        return None;
    }

    if is_state {
        match parts.first_mut() {
            Some(ConcatPart::Lit(first)) => {
                *first = format!("__{first}");
            }
            _ => {
                parts.insert(0, ConcatPart::Lit("__".to_string()));
            }
        }
    }

    let starts_with_lit = matches!(parts.first(), Some(ConcatPart::Lit(_)));
    let ends_with_lit = matches!(parts.last(), Some(ConcatPart::Lit(_)));
    let literals: Vec<String> = parts
        .into_iter()
        .filter_map(|p| match p {
            ConcatPart::Lit(s) if !s.is_empty() => Some(s),
            _ => None,
        })
        .collect();

    if literals.is_empty() {
        return None;
    }

    Some(LuaVarWritePattern {
        scope: "chat",
        starts_with_lit,
        ends_with_lit,
        literals,
    })
}

struct LuaVarCollector<'a> {
    source: &'a str,
    hits: Vec<LuaVarHit>,
    dynamic_writes: Vec<LuaVarWritePattern>,
}

impl Visitor for LuaVarCollector<'_> {
    fn visit_function_call(&mut self, call: &FunctionCall) {
        let Prefix::Name(name_tok) = call.prefix() else {
            return;
        };
        let fn_name = name_tok.token().to_string();
        let Some(Suffix::Call(Call::AnonymousCall(FunctionArgs::Parentheses {
            arguments, ..
        }))) = call.suffixes().next()
        else {
            return;
        };
        let Some(arg_expr) = arguments.iter().nth(1) else {
            return;
        };

        let Expression::String(str_tok) = arg_expr else {
            if let Some(pat) = extract_dynamic_write_pattern(self.source, &fn_name, arg_expr) {
                if !self.dynamic_writes.contains(&pat) {
                    self.dynamic_writes.push(pat);
                }
            }
            return;
        };

        let tok = str_tok.token();
        let start = tok.start_position().bytes();
        let end = tok.end_position().bytes();
        let line = tok.start_position().line();
        if end > self.source.len() || start >= end {
            return;
        }
        let Some((raw_key, _, _)) = unquote_lua_literal(&self.source[start..end]) else {
            return;
        };
        if raw_key.is_empty() {
            return;
        }
        if let Some((effective_var, scope, access)) = classify_call(&fn_name, &raw_key) {
            self.hits.push(LuaVarHit {
                fn_name,
                raw_key,
                effective_var,
                scope,
                access,
                line,
                token_start: start,
                token_end: end,
            });
        }
    }
}

fn is_risu_callback_name(name: &str) -> bool {
    matches!(name, "onStart" | "onInput" | "onOutput" | "onButtonClick")
}

struct LuaCallbackDetector {
    found: bool,
}

impl Visitor for LuaCallbackDetector {
    fn visit_function_call(&mut self, call: &FunctionCall) {
        if self.found {
            return;
        }
        if let Prefix::Name(tok) = call.prefix() {
            let name = tok.token().to_string();
            if matches!(
                name.as_str(),
                "listenEdit" | "uikobo_chain" | "uikobo_route_button"
            ) {
                self.found = true;
            }
        }
    }

    fn visit_function_declaration(&mut self, decl: &FunctionDeclaration) {
        if self.found {
            return;
        }
        let fname = decl.name();
        if fname.method_name().is_none() {
            let names: Vec<String> = fname
                .names()
                .iter()
                .map(|t| t.token().to_string())
                .collect();
            if (names.len() == 1 && is_risu_callback_name(&names[0]))
                || (names.len() == 2 && names[0] == "_G" && is_risu_callback_name(&names[1]))
            {
                self.found = true;
            }
        }
    }

    fn visit_assignment(&mut self, assign: &Assignment) {
        if self.found {
            return;
        }
        for var in assign.variables() {
            match var {
                Var::Name(tok) if is_risu_callback_name(&tok.token().to_string()) => {
                    self.found = true;
                    return;
                }
                Var::Expression(var_expr) => {
                    if let Prefix::Name(prefix_tok) = var_expr.prefix() {
                        if prefix_tok.token().to_string() == "_G" {
                            let mut suffixes = var_expr.suffixes();
                            match (suffixes.next(), suffixes.next()) {
                                (Some(Suffix::Index(Index::Dot { name, .. })), None)
                                    if is_risu_callback_name(&name.token().to_string()) =>
                                {
                                    self.found = true;
                                    return;
                                }
                                (Some(Suffix::Index(Index::Brackets { .. })), None) => {
                                    self.found = true;
                                    return;
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

// External constraint: Windows MSVC default main-thread stack is 1 MB; full-moon's recursive AST
// parser can overflow 1 MB on real 30 KB+ Lua scripts when invoked beneath deep call stacks.
const LUA_PARSER_STACK_BYTES: usize = 16 * 1024 * 1024;
const LUA_PARSER_THREAD_THRESHOLD: usize = 1024;

fn run_with_lua_parser_stack<T: Send>(code: &str, f: fn(&str) -> T) -> T {
    if code.len() < LUA_PARSER_THREAD_THRESHOLD {
        return f(code);
    }
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("uifumi-lua-ast".into())
            .stack_size(LUA_PARSER_STACK_BYTES)
            .spawn_scoped(scope, move || f(code))
        {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload)),
            Err(_) => f(code),
        }
    })
}

fn registers_lua_callbacks_inner(code: &str) -> bool {
    let Ok(ast) = full_moon::parse(code) else {
        return false;
    };
    let mut detector = LuaCallbackDetector { found: false };
    detector.visit_ast(&ast);
    detector.found
}

pub fn registers_lua_callbacks(code: &str) -> bool {
    run_with_lua_parser_stack(code, registers_lua_callbacks_inner)
}

fn analyze_lua_vars_inner(code: &str) -> Result<Vec<LuaVarHit>, Vec<full_moon::Error>> {
    let ast = full_moon::parse(code)?;
    let mut collector = LuaVarCollector {
        source: code,
        hits: Vec::new(),
        dynamic_writes: Vec::new(),
    };
    collector.visit_ast(&ast);
    Ok(collector.hits)
}

pub fn analyze_lua_vars(code: &str) -> Result<Vec<LuaVarHit>, Vec<full_moon::Error>> {
    run_with_lua_parser_stack(code, analyze_lua_vars_inner)
}

fn analyze_lua_detailed_inner(code: &str) -> Result<LuaAnalysisReport, Vec<LuaSyntaxError>> {
    let ast = full_moon::parse(code)
        .map_err(|errs| errs.iter().map(lua_error_location).collect::<Vec<_>>())?;
    let mut collector = LuaVarCollector {
        source: code,
        hits: Vec::new(),
        dynamic_writes: Vec::new(),
    };
    collector.visit_ast(&ast);
    Ok(LuaAnalysisReport {
        hits: collector.hits,
        dynamic_writes: collector.dynamic_writes,
    })
}

pub fn analyze_lua_detailed(code: &str) -> Result<LuaAnalysisReport, Vec<LuaSyntaxError>> {
    run_with_lua_parser_stack(code, analyze_lua_detailed_inner)
}

pub fn analyze_lua(code: &str) -> Result<Vec<LuaVarHit>, Vec<LuaSyntaxError>> {
    analyze_lua_detailed(code).map(|r| r.hits)
}

pub fn rename_lua_var(code: &str, old_name: &str, new_name: &str) -> (String, usize) {
    if code.is_empty() {
        return (String::new(), 0);
    }

    let old_toggle = format!("toggle_{old_name}");
    let new_toggle = format!("toggle_{new_name}");

    if let Ok(hits) = analyze_lua_vars(code) {
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        for hit in hits {
            let Some((_, open_q, close_q)) =
                unquote_lua_literal(&code[hit.token_start..hit.token_end])
            else {
                continue;
            };
            match hit.fn_name.as_str() {
                "getChatVar" | "setChatVar" | "setChatVarChanged" => {
                    if hit.raw_key == old_name {
                        edits.push((
                            hit.token_start,
                            hit.token_end,
                            format!("{open_q}{new_name}{close_q}"),
                        ));
                    }
                }
                "getGlobalVar" => {
                    if hit.raw_key == old_name {
                        edits.push((
                            hit.token_start,
                            hit.token_end,
                            format!("{open_q}{new_name}{close_q}"),
                        ));
                    } else if hit.raw_key == old_toggle {
                        edits.push((
                            hit.token_start,
                            hit.token_end,
                            format!("{open_q}{new_toggle}{close_q}"),
                        ));
                    }
                }
                "getState" | "setState" | "setStateChanged" => {
                    if let Some(state_old) = old_name.strip_prefix("__") {
                        if hit.raw_key == state_old {
                            let state_new = new_name.strip_prefix("__").unwrap_or(new_name);
                            edits.push((
                                hit.token_start,
                                hit.token_end,
                                format!("{open_q}{state_new}{close_q}"),
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        if edits.is_empty() {
            return (code.to_string(), 0);
        }
        edits.sort_by_key(|e| std::cmp::Reverse(e.0));
        let mut out = code.to_string();
        let count = edits.len();
        for (start, end, rep) in edits {
            out.replace_range(start..end, &rep);
        }
        return (out, count);
    }

    let esc = regex::escape(old_name);
    let mut count = 0usize;
    let lua_re = Regex::new(&format!(
        r#"(\b(?:getChatVar|setChatVar|setChatVarChanged|getGlobalVar)\s*\([^,)]*,\s*['"]){esc}(['"])"#
    ))
    .unwrap();
    let mut out = lua_re
        .replace_all(code, |caps: &Captures| {
            count += 1;
            format!("{}{new_name}{}", &caps[1], &caps[2])
        })
        .into_owned();

    let toggle_re = Regex::new(&format!(
        r#"(\bgetGlobalVar\s*\([^,)]*,\s*['"]){}(['"])"#,
        regex::escape(&old_toggle)
    ))
    .unwrap();
    out = toggle_re
        .replace_all(&out, |caps: &Captures| {
            count += 1;
            format!("{}{new_toggle}{}", &caps[1], &caps[2])
        })
        .into_owned();

    if let Some(state_old) = old_name.strip_prefix("__") {
        let state_new = new_name.strip_prefix("__").unwrap_or(new_name);
        let st_re = Regex::new(&format!(
            r#"(\b(?:getState|setState|setStateChanged)\s*\([^,)]*,\s*['"]){}(['"])"#,
            regex::escape(state_old)
        ))
        .unwrap();
        out = st_re
            .replace_all(&out, |caps: &Captures| {
                count += 1;
                format!("{}{state_new}{}", &caps[1], &caps[2])
            })
            .into_owned();
    }
    (out, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ast_ignores_comments_and_handles_multibyte_korean_offsets() {
        let src = "-- 한글 주석: getChatVar(id, 'hp') 건드리지 마세요\nlocal msg = \"setChatVar(id, 'hp', 1)\"\nlocal cur = getChatVar(id, 'hp')\nsetChatVar(id, \"hp\", cur)\n";
        let hits = analyze_lua_vars(src).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].access, "read");
        assert_eq!(hits[0].line, 3);
        assert_eq!(hits[1].access, "write");
        assert_eq!(hits[1].line, 4);

        let (renamed, count) = rename_lua_var(src, "hp", "health");
        assert_eq!(count, 2);
        assert!(renamed.contains("-- 한글 주석: getChatVar(id, 'hp')"));
        assert!(renamed.contains("\"setChatVar(id, 'hp', 1)\""));
        assert!(renamed.contains("getChatVar(id, 'health')"));
        assert!(renamed.contains("setChatVar(id, \"health\", cur)"));
    }

    #[test]
    fn callback_detection_uses_ast_and_ignores_comments_and_strings() {
        let commented = "-- function onStart(id) end\nlocal s = \"listenEdit('editDisplay', f)\"\nlocal function onOutput() end\n";
        assert!(!registers_lua_callbacks(commented));
        assert!(registers_lua_callbacks("function onStart(id) end"));
        assert!(registers_lua_callbacks("onOutput = async(function(id, t) end)"));
        assert!(registers_lua_callbacks("_G.onInput = function(id) end"));
        assert!(registers_lua_callbacks("listenEdit('editDisplay', function(id, t) return t end)"));
    }

    #[test]
    fn syntax_errors_report_actual_line_and_column() {
        let bad = "local x = 1\nlocal y = 2\nlocal z = (\n";
        let errs = analyze_lua(bad).unwrap_err();
        assert!(!errs.is_empty());
        assert!(errs[0].line >= 3, "expected error at line >= 3, got {:?}", errs[0]);
    }

    #[test]
    fn large_nested_lua_script_does_not_overflow_one_mb_stack_thread() {
        let mut script = String::from("local function dispatch(id, k)\n  if k == 0 then\n    setChatVar(id, 'v0', '0')\n");
        for i in 1..=220 {
            script.push_str(&format!(
                "  elseif k == {i} then\n    local s = 'a' .. 'b' .. 'c' .. 'd' .. 'e' .. tostring({i})\n    setChatVar(id, 'v', s)\n"
            ));
        }
        script.push_str("  end\nend\nuikobo_chain('onOutput', function(id, data) dispatch(id, 1); return data end)\n");
        assert!(script.len() > 20_000);

        let handle = std::thread::Builder::new()
            .name("test-1mb-stack".into())
            .stack_size(1024 * 1024)
            .spawn(move || {
                assert!(registers_lua_callbacks(&script));
                let report = analyze_lua_detailed(&script).unwrap();
                assert!(!report.hits.is_empty());
            })
            .unwrap();
        handle.join().unwrap();
    }
}
