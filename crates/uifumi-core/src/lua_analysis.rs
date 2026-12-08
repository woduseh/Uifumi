use crate::cbs::Severity;
use full_moon::{
    ast::{
        Assignment, BinOp, Block, Call, Expression, Field, FunctionArgs, FunctionBody,
        FunctionCall, FunctionDeclaration, Index, LastStmt, Parameter, Prefix, Stmt, Suffix, Var,
    },
    node::Node,
    visitors::Visitor,
};
use regex::{Captures, Regex};
use std::collections::HashSet;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaLint {
    pub code: &'static str,
    pub severity: Severity,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LuaAnalysisReport {
    pub hits: Vec<LuaVarHit>,
    pub dynamic_writes: Vec<LuaVarWritePattern>,
    pub lints: Vec<LuaLint>,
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

fn is_blocked_uimori_global(name: &str) -> bool {
    matches!(
        name,
        "sleep"
            | "request"
            | "generateImage"
            | "similarity"
            | "getCharacterImage"
            | "getPersonaImage"
            | "setName"
            | "setDescription"
            | "setCharacterFirstMessage"
            | "setBackgroundEmbedding"
            | "loadLoreBooks"
            | "upsertLocalLoreBook"
            | "log"
            | "logMain"
    )
}

fn is_promise_api(name: &str) -> bool {
    matches!(
        name,
        "alertInput" | "alertSelect" | "alertConfirm" | "getTokens" | "hash" | "simpleLLM"
    )
}

fn is_editdisplay_forbidden_api(name: &str) -> bool {
    matches!(
        name,
        "addChat"
            | "setChat"
            | "setChatRole"
            | "insertChat"
            | "removeChat"
            | "cutChat"
            | "setFullChat"
            | "LLM"
            | "axLLM"
            | "simpleLLM"
    )
}

fn extract_string_arg(source: &str, expr: &Expression) -> Option<String> {
    if let Expression::String(tok) = expr {
        let t = tok.token();
        let s = t.start_position().bytes();
        let e = t.end_position().bytes();
        if s < e && e <= source.len() {
            return unquote_lua_literal(&source[s..e]).map(|(v, _, _)| v);
        }
    }
    None
}

fn extract_single_call_string(source: &str, args: &FunctionArgs) -> Option<String> {
    match args {
        FunctionArgs::String(tok) => {
            let t = tok.token();
            let s = t.start_position().bytes();
            let e = t.end_position().bytes();
            if s < e && e <= source.len() {
                return unquote_lua_literal(&source[s..e]).map(|(v, _, _)| v);
            }
            None
        }
        FunctionArgs::Parentheses { arguments, .. } => {
            let first = arguments.iter().next()?;
            extract_string_arg(source, first)
        }
        _ => None,
    }
}

struct EditDisplayNamedFinder<'a> {
    source: &'a str,
    named_handlers: HashSet<String>,
}

impl Visitor for EditDisplayNamedFinder<'_> {
    fn visit_function_call(&mut self, call: &FunctionCall) {
        let Prefix::Name(tok) = call.prefix() else {
            return;
        };
        if tok.token().to_string() != "listenEdit" {
            return;
        }
        let Some(Suffix::Call(Call::AnonymousCall(FunctionArgs::Parentheses {
            arguments, ..
        }))) = call.suffixes().next()
        else {
            return;
        };
        let mut it = arguments.iter();
        let (Some(first), Some(second)) = (it.next(), it.next()) else {
            return;
        };
        if extract_string_arg(self.source, first).as_deref() == Some("editDisplay") {
            match second {
                Expression::Var(Var::Name(fn_tok)) => {
                    self.named_handlers.insert(fn_tok.token().to_string());
                }
                Expression::FunctionCall(inner_call) => {
                    if let Prefix::Name(p) = inner_call.prefix() {
                        if p.token().to_string() == "async" {
                            if let Some(Suffix::Call(Call::AnonymousCall(
                                FunctionArgs::Parentheses { arguments: inner_args, .. },
                            ))) = inner_call.suffixes().next()
                            {
                                if let Some(Expression::Var(Var::Name(fn_tok))) =
                                    inner_args.iter().next()
                                {
                                    self.named_handlers.insert(fn_tok.token().to_string());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

struct HookReadCollector<'a> {
    source: &'a str,
    hooks: HashSet<String>,
}

impl Visitor for HookReadCollector<'_> {
    fn visit_function_call(&mut self, call: &FunctionCall) {
        if let Prefix::Name(tok) = call.prefix() {
            if tok.token().to_string() == "rawget" {
                if let Some(Suffix::Call(Call::AnonymousCall(FunctionArgs::Parentheses {
                    arguments,
                    ..
                }))) = call.suffixes().next()
                {
                    let mut it = arguments.iter();
                    if let (Some(Expression::Var(Var::Name(tbl))), Some(key_expr)) =
                        (it.next(), it.next())
                    {
                        if tbl.token().to_string() == "_G" {
                            if let Some(n) = extract_string_arg(self.source, key_expr) {
                                if is_risu_callback_name(&n) {
                                    self.hooks.insert(n);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn visit_var(&mut self, var: &Var) {
        match var {
            Var::Name(tok) => {
                let name = tok.token().to_string();
                if is_risu_callback_name(&name) {
                    self.hooks.insert(name);
                }
            }
            Var::Expression(ve) => {
                if let Prefix::Name(ptok) = ve.prefix() {
                    if ptok.token().to_string() == "_G" {
                        if let Some(Suffix::Index(idx)) = ve.suffixes().next() {
                            match idx {
                                Index::Dot { name, .. } => {
                                    let n = name.token().to_string();
                                    if is_risu_callback_name(&n) {
                                        self.hooks.insert(n);
                                    }
                                }
                                Index::Brackets { expression, .. } => {
                                    if let Some(n) = extract_string_arg(self.source, expression) {
                                        if is_risu_callback_name(&n) {
                                            self.hooks.insert(n);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

struct LuaLintAnalyzer<'a> {
    source: &'a str,
    named_edit_display: HashSet<String>,
    scopes: Vec<HashSet<String>>,
    backed_up_hooks: HashSet<String>,
    edit_display_depth: usize,
    lints: Vec<LuaLint>,
}

impl<'a> LuaLintAnalyzer<'a> {
    fn new(source: &'a str, named_edit_display: HashSet<String>) -> Self {
        Self {
            source,
            named_edit_display,
            scopes: vec![HashSet::new()],
            backed_up_hooks: HashSet::new(),
            edit_display_depth: 0,
            lints: Vec::new(),
        }
    }

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().rev().any(|s| s.contains(name))
    }

    fn declare_local(&mut self, name: String) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name);
        }
    }

    fn record_hook_reads_in_expr(&mut self, expr: &Expression) {
        let mut rc = HookReadCollector {
            source: self.source,
            hooks: HashSet::new(),
        };
        full_moon::visitors::Visit::visit(expr, &mut rc);
        self.backed_up_hooks.extend(rc.hooks);
    }

    fn pos_of<N: Node>(node: &N) -> (usize, usize) {
        node.start_position()
            .map(|p| (p.line().max(1), p.character().max(1)))
            .unwrap_or((1, 1))
    }

    fn check_global_hook_write(&mut self, hook: &str, line: usize, column: usize) {
        if !self.backed_up_hooks.contains(hook) {
            self.lints.push(LuaLint {
                code: "lua.unchained-global-hook",
                severity: Severity::Warning,
                line,
                column,
                message: format!(
                    "전역 훅 '{hook}'을 이전 핸들러 백업 없이 덮어쓰고 있습니다. 다중 모듈 공존을 위해 기존 _G.{hook}을 체이닝하세요."
                ),
            });
        }
    }

    fn visit_block_scoped(&mut self, block: &Block, is_chunk_root: bool) {
        self.scopes.push(HashSet::new());
        for stmt in block.stmts() {
            self.visit_stmt(stmt, is_chunk_root);
        }
        if let Some(last) = block.last_stmt() {
            match last {
                LastStmt::Return(ret) => {
                    for expr in ret.returns() {
                        self.visit_expr(expr);
                    }
                }
                LastStmt::Break(_) => {}
                _ => {}
            }
        }
        self.scopes.pop();
    }

    fn visit_func_body(&mut self, body: &FunctionBody, in_edit_display: bool) {
        self.scopes.push(HashSet::new());
        for param in body.parameters() {
            if let Parameter::Name(tok) = param {
                self.declare_local(tok.token().to_string());
            }
        }
        if in_edit_display {
            self.edit_display_depth += 1;
        }
        for stmt in body.block().stmts() {
            self.visit_stmt(stmt, false);
        }
        if let Some(LastStmt::Return(ret)) = body.block().last_stmt() {
            for expr in ret.returns() {
                self.visit_expr(expr);
            }
        }
        if in_edit_display {
            self.edit_display_depth -= 1;
        }
        self.scopes.pop();
    }

    fn visit_stmt(&mut self, stmt: &Stmt, is_chunk_root: bool) {
        match stmt {
            Stmt::LocalAssignment(la) => {
                let names: Vec<String> = la.names().iter().map(|t| t.token().to_string()).collect();
                for (idx, expr) in la.expressions().iter().enumerate() {
                    if is_chunk_root {
                        self.record_hook_reads_in_expr(expr);
                    }
                    let is_ed_fn = names
                        .get(idx)
                        .is_some_and(|n| self.named_edit_display.contains(n));
                    if is_ed_fn {
                        self.edit_display_depth += 1;
                        self.visit_expr(expr);
                        self.edit_display_depth -= 1;
                        continue;
                    }
                    self.visit_expr(expr);
                }
                for name in names {
                    self.declare_local(name);
                }
            }
            Stmt::LocalFunction(lf) => {
                let name = lf.name().token().to_string();
                self.declare_local(name.clone());
                let is_ed = self.named_edit_display.contains(&name);
                self.visit_func_body(lf.body(), is_ed);
            }
            Stmt::FunctionDeclaration(fd) => {
                let fname = fd.name();
                let mut is_ed = false;
                if fname.method_name().is_none() {
                    let parts: Vec<String> = fname
                        .names()
                        .iter()
                        .map(|t| t.token().to_string())
                        .collect();
                    if parts.len() == 1 {
                        is_ed = self.named_edit_display.contains(&parts[0]);
                        if is_chunk_root && is_risu_callback_name(&parts[0]) && !self.is_local(&parts[0]) {
                            let (line, col) = Self::pos_of(fd);
                            self.check_global_hook_write(&parts[0], line, col);
                        }
                    } else if parts.len() == 2 && parts[0] == "_G" && is_chunk_root && is_risu_callback_name(&parts[1]) {
                        let (line, col) = Self::pos_of(fd);
                        self.check_global_hook_write(&parts[1], line, col);
                    }
                }
                self.visit_func_body(fd.body(), is_ed);
            }
            Stmt::Assignment(assign) => {
                let vars: Vec<&Var> = assign.variables().iter().collect();
                for (idx, expr) in assign.expressions().iter().enumerate() {
                    if is_chunk_root {
                        self.record_hook_reads_in_expr(expr);
                    }
                    let is_ed_fn = matches!(
                        vars.get(idx),
                        Some(Var::Name(tok)) if self.named_edit_display.contains(&tok.token().to_string())
                    );
                    if is_ed_fn {
                        self.edit_display_depth += 1;
                        self.visit_expr(expr);
                        self.edit_display_depth -= 1;
                        continue;
                    }
                    self.visit_expr(expr);
                }
                for var in vars {
                    if let Var::Expression(ve) = var {
                        self.visit_prefix(ve.prefix());
                        for suf in ve.suffixes() {
                            self.visit_suffix(suf);
                        }
                    }
                    if is_chunk_root {
                        let target_hook = match var {
                            Var::Name(tok) => {
                                let n = tok.token().to_string();
                                if is_risu_callback_name(&n) && !self.is_local(&n) {
                                    Some(n)
                                } else {
                                    None
                                }
                            }
                            Var::Expression(ve) => match ve.prefix() {
                                Prefix::Name(ptok) if ptok.token().to_string() == "_G" => {
                                    let mut sufs = ve.suffixes();
                                    match (sufs.next(), sufs.next()) {
                                        (Some(Suffix::Index(Index::Dot { name, .. })), None) => {
                                            let n = name.token().to_string();
                                            is_risu_callback_name(&n).then_some(n)
                                        }
                                        (
                                            Some(Suffix::Index(Index::Brackets { expression, .. })),
                                            None,
                                        ) => extract_string_arg(self.source, expression)
                                            .filter(|n| is_risu_callback_name(n)),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(hook) = target_hook {
                            let (line, col) = Self::pos_of(assign);
                            self.check_global_hook_write(&hook, line, col);
                        }
                    }
                }
            }
            Stmt::FunctionCall(call) => self.visit_call(call),
            Stmt::Do(d) => self.visit_block_scoped(d.block(), false),
            Stmt::While(w) => {
                self.visit_expr(w.condition());
                self.visit_block_scoped(w.block(), false);
            }
            Stmt::Repeat(r) => {
                self.scopes.push(HashSet::new());
                for s in r.block().stmts() {
                    self.visit_stmt(s, false);
                }
                self.visit_expr(r.until());
                self.scopes.pop();
            }
            Stmt::If(if_stmt) => {
                self.visit_expr(if_stmt.condition());
                self.visit_block_scoped(if_stmt.block(), false);
                if let Some(else_ifs) = if_stmt.else_if() {
                    for ei in else_ifs {
                        self.visit_expr(ei.condition());
                        self.visit_block_scoped(ei.block(), false);
                    }
                }
                if let Some(else_blk) = if_stmt.else_block() {
                    self.visit_block_scoped(else_blk, false);
                }
            }
            Stmt::NumericFor(nf) => {
                self.visit_expr(nf.start());
                self.visit_expr(nf.end());
                if let Some(step) = nf.step() {
                    self.visit_expr(step);
                }
                self.scopes.push(HashSet::new());
                self.declare_local(nf.index_variable().token().to_string());
                for s in nf.block().stmts() {
                    self.visit_stmt(s, false);
                }
                if let Some(LastStmt::Return(ret)) = nf.block().last_stmt() {
                    for expr in ret.returns() {
                        self.visit_expr(expr);
                    }
                }
                self.scopes.pop();
            }
            Stmt::GenericFor(gf) => {
                for expr in gf.expressions() {
                    self.visit_expr(expr);
                }
                self.scopes.push(HashSet::new());
                for name in gf.names() {
                    self.declare_local(name.token().to_string());
                }
                for s in gf.block().stmts() {
                    self.visit_stmt(s, false);
                }
                if let Some(LastStmt::Return(ret)) = gf.block().last_stmt() {
                    for expr in ret.returns() {
                        self.visit_expr(expr);
                    }
                }
                self.scopes.pop();
            }
            _ => {}
        }
    }

    fn visit_prefix(&mut self, prefix: &Prefix) {
        if let Prefix::Expression(expr) = prefix {
            self.visit_expr(expr);
        }
    }

    fn visit_args(&mut self, args: &FunctionArgs) {
        match args {
            FunctionArgs::Parentheses { arguments, .. } => {
                for expr in arguments {
                    self.visit_expr(expr);
                }
            }
            FunctionArgs::TableConstructor(tc) => {
                for field in tc.fields() {
                    match field {
                        Field::ExpressionKey { key, value, .. } => {
                            self.visit_expr(key);
                            self.visit_expr(value);
                        }
                        Field::NameKey { value, .. } | Field::NoKey(value) => {
                            self.visit_expr(value);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn visit_suffix(&mut self, suf: &Suffix) {
        match suf {
            Suffix::Call(Call::AnonymousCall(args)) => self.visit_args(args),
            Suffix::Call(Call::MethodCall(mc)) => self.visit_args(mc.args()),
            Suffix::Index(Index::Brackets { expression, .. }) => self.visit_expr(expression),
            _ => {}
        }
    }

    fn visit_call(&mut self, call: &FunctionCall) {
        let sufs: Vec<&Suffix> = call.suffixes().collect();
        let (line, col) = Self::pos_of(call);

        if let Prefix::Name(name_tok) = call.prefix() {
            let base = name_tok.token().to_string();
            let shadowed = self.is_local(&base);

            if !shadowed {
                if let Some(Suffix::Call(Call::AnonymousCall(args))) = sufs.first() {
                    if is_blocked_uimori_global(&base) {
                        self.lints.push(LuaLint {
                            code: "lua.blocked-uimori-api",
                            severity: Severity::Warning,
                            line,
                            column: col,
                            message: format!(
                                "'{base}()'는 Uimori Lua 샌드박스에서 차단되어 런타임 오류를 유발합니다."
                            ),
                        });
                    } else if base == "require" {
                        if let Some(mod_name) = extract_single_call_string(self.source, args) {
                            if mod_name != "json" {
                                self.lints.push(LuaLint {
                                    code: "lua.blocked-uimori-api",
                                    severity: Severity::Warning,
                                    line,
                                    column: col,
                                    message: format!(
                                        "Uimori Lua 샌드박스에서는 require(\"json\")만 허용됩니다(현재: \"{mod_name}\")."
                                    ),
                                });
                            }
                        }
                    } else if base == "print" {
                        self.lints.push(LuaLint {
                            code: "lua.wasm-missing-global",
                            severity: Severity::Warning,
                            line,
                            column: col,
                            message: "print()는 Uimori WASM Lua 샌드박스에 노출되지 않습니다. 디버그 출력을 제거하세요.".into(),
                        });
                    }

                    let has_await_suffix = matches!(
                        sufs.get(1),
                        Some(Suffix::Call(Call::MethodCall(mc)))
                            if mc.name().token().to_string() == "await"
                    );
                    if matches!(base.as_str(), "LLM" | "axLLM") && has_await_suffix {
                        self.lints.push(LuaLint {
                            code: "lua.double-await-llm",
                            severity: Severity::Error,
                            line,
                            column: col,
                            message: format!(
                                "{base}()는 내부적으로 이미 await하므로 ':await()'를 중복 호출하지 마세요."
                            ),
                        });
                    }
                    if is_promise_api(&base) && !has_await_suffix {
                        self.lints.push(LuaLint {
                            code: "lua.missing-await-promise",
                            severity: Severity::Warning,
                            line,
                            column: col,
                            message: format!(
                                "{base}()는 Promise를 반환하므로 async() 핸들러 안에서 ':await()'를 붙여 호출하세요."
                            ),
                        });
                    }
                    if self.edit_display_depth > 0 && is_editdisplay_forbidden_api(&base) {
                        self.lints.push(LuaLint {
                            code: "lua.editdisplay-mutation",
                            severity: Severity::Error,
                            line,
                            column: col,
                            message: format!(
                                "editDisplay 콜백 안에서는 채팅 변이·LLM API('{base}()')를 호출할 수 없습니다."
                            ),
                        });
                    }

                    // Special-case inline listenEdit("editDisplay", function(...) ... end) or async(function(...) ... end)
                    if base == "listenEdit" {
                        if let FunctionArgs::Parentheses { arguments, .. } = args {
                            let mut it = arguments.iter();
                            if let (Some(first), Some(second)) = (it.next(), it.next()) {
                                if extract_string_arg(self.source, first).as_deref()
                                    == Some("editDisplay")
                                {
                                    self.visit_expr(first);
                                    self.edit_display_depth += 1;
                                    self.visit_expr(second);
                                    self.edit_display_depth -= 1;
                                    for extra in it {
                                        self.visit_expr(extra);
                                    }
                                    for suf in sufs.iter().skip(1) {
                                        self.visit_suffix(suf);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                } else if let (
                    Some(Suffix::Index(Index::Dot { name: field_tok, .. })),
                    Some(Suffix::Call(Call::AnonymousCall(_))),
                ) = (sufs.first(), sufs.get(1))
                {
                    let field = field_tok.token().to_string();
                    if base == "math" && field == "randomseed" {
                        self.lints.push(LuaLint {
                            code: "lua.blocked-uimori-api",
                            severity: Severity::Warning,
                            line,
                            column: col,
                            message: "math.randomseed()는 Uimori Lua 샌드박스에서 차단되어 런타임 오류를 유발합니다.".into(),
                        });
                    } else if base == "os" && matches!(field.as_str(), "time" | "date") {
                        self.lints.push(LuaLint {
                            code: "lua.wasm-missing-global",
                            severity: Severity::Warning,
                            line,
                            column: col,
                            message: format!(
                                "os.{field}()는 Uimori WASM Lua에 없습니다. tonumber(cbs(\"{{{{unixtime}}}}\"))을 사용하세요."
                            ),
                        });
                    }
                }
            }
        }

        self.visit_prefix(call.prefix());
        for suf in sufs {
            self.visit_suffix(suf);
        }
    }

    fn visit_expr(&mut self, expr: &Expression) {
        match expr {
            Expression::BinaryOperator { lhs, rhs, .. } => {
                self.visit_expr(lhs);
                self.visit_expr(rhs);
            }
            Expression::Parentheses { expression, .. }
            | Expression::UnaryOperator { expression, .. } => {
                self.visit_expr(expression);
            }
            Expression::Function(anon) => self.visit_func_body(anon.body(), false),
            Expression::FunctionCall(call) => self.visit_call(call),
            Expression::TableConstructor(tc) => {
                for field in tc.fields() {
                    match field {
                        Field::ExpressionKey { key, value, .. } => {
                            self.visit_expr(key);
                            self.visit_expr(value);
                        }
                        Field::NameKey { value, .. } | Field::NoKey(value) => {
                            self.visit_expr(value);
                        }
                        _ => {}
                    }
                }
            }
            Expression::Var(Var::Expression(ve)) => {
                if let Prefix::Name(ptok) = ve.prefix() {
                    if ptok.token().to_string() == "os" && !self.is_local("os") {
                        if let Some(Suffix::Index(Index::Dot { name, .. })) = ve.suffixes().next() {
                            let f = name.token().to_string();
                            if matches!(f.as_str(), "time" | "date") {
                                let (line, col) = Self::pos_of(ve);
                                self.lints.push(LuaLint {
                                    code: "lua.wasm-missing-global",
                                    severity: Severity::Warning,
                                    line,
                                    column: col,
                                    message: format!(
                                        "os.{f}는 Uimori WASM Lua에 없습니다. tonumber(cbs(\"{{{{unixtime}}}}\"))을 사용하세요."
                                    ),
                                });
                            }
                        }
                    }
                }
                self.visit_prefix(ve.prefix());
                for suf in ve.suffixes() {
                    self.visit_suffix(suf);
                }
            }
            _ => {}
        }
    }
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

    let mut ed_finder = EditDisplayNamedFinder {
        source: code,
        named_handlers: HashSet::new(),
    };
    ed_finder.visit_ast(&ast);

    let mut lint_analyzer = LuaLintAnalyzer::new(code, ed_finder.named_handlers);
    lint_analyzer.visit_block_scoped(ast.nodes(), true);

    Ok(LuaAnalysisReport {
        hits: collector.hits,
        dynamic_writes: collector.dynamic_writes,
        lints: lint_analyzer.lints,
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
    let Ok(lua_re) = Regex::new(&format!(
        r#"(\b(?:getChatVar|setChatVar|setChatVarChanged|getGlobalVar)\s*\([^,)]*,\s*['"]){esc}(['"])"#
    )) else {
        return (code.to_string(), 0);
    };
    let mut out = lua_re
        .replace_all(code, |caps: &Captures| {
            count += 1;
            format!("{}{new_name}{}", &caps[1], &caps[2])
        })
        .into_owned();

    if let Ok(toggle_re) = Regex::new(&format!(
        r#"(\bgetGlobalVar\s*\([^,)]*,\s*['"]){}(['"])"#,
        regex::escape(&old_toggle)
    )) {
        out = toggle_re
            .replace_all(&out, |caps: &Captures| {
                count += 1;
                format!("{}{new_toggle}{}", &caps[1], &caps[2])
            })
            .into_owned();
    }

    if let Some(state_old) = old_name.strip_prefix("__") {
        let state_new = new_name.strip_prefix("__").unwrap_or(new_name);
        if let Ok(st_re) = Regex::new(&format!(
            r#"(\b(?:getState|setState|setStateChanged)\s*\([^,)]*,\s*['"]){}(['"])"#,
            regex::escape(state_old)
        )) {
            out = st_re
                .replace_all(&out, |caps: &Captures| {
                    count += 1;
                    format!("{}{state_new}{}", &caps[1], &caps[2])
                })
                .into_owned();
        }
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

    #[test]
    fn ast_lints_cover_sandbox_shadowing_editdisplay_await_and_hook_chaining() {
        let shadowed_clean = r#"
local json = require("json")
local function log(msg)
  return msg
end
log("safe local shadow")
local prev_out = _G.onOutput
function onOutput(id)
  if prev_out then prev_out(id) end
  local ok = alertConfirm(
    id,
    "Proceed?"
  ):await()
  return ok
end
"#;
        let clean_rep = analyze_lua_detailed(shadowed_clean).unwrap();
        assert!(
            clean_rep.lints.is_empty(),
            "expected zero lints for clean chained/shadowed Lua, got: {:?}",
            clean_rep.lints
        );

        let buggy = r#"
local http = require("http")
log("blocked")
print("missing")
local t = os.time()
math.randomseed(1)
function onStart(id)
  local r = LLM(id, build_prompt(id)):await()
  alertConfirm(id, "no await")
  return r
end
local function named_display(id, text)
  setChat(id, 0, "bad")
  return text
end
listenEdit("editDisplay", named_display)
listenEdit("editDisplay", async(function(id, text)
  addChat(id, "assistant", "bad")
  return text
end))
"#;
        let rep = analyze_lua_detailed(buggy).unwrap();
        let codes: Vec<&str> = rep.lints.iter().map(|l| l.code).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.blocked-uimori-api").count(),
            3,
            "require(http), log(), math.randomseed(): {:?}",
            rep.lints
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.wasm-missing-global").count(),
            2,
            "print(), os.time(): {:?}",
            rep.lints
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.unchained-global-hook").count(),
            1,
            "unchained onStart: {:?}",
            rep.lints
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.double-await-llm").count(),
            1,
            "LLM(id, fn(x)):await(): {:?}",
            rep.lints
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.missing-await-promise").count(),
            1,
            "alertConfirm without :await(): {:?}",
            rep.lints
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.editdisplay-mutation").count(),
            2,
            "named + inline async editDisplay mutation: {:?}",
            rep.lints
        );
    }
}
