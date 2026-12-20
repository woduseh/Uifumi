use crate::cbs::Severity;
use full_moon::{
    ast::{
        Assignment, BinOp, Block, Call, Expression, Field, FunctionArgs, FunctionBody,
        FunctionCall, FunctionDeclaration, Index, LastStmt, Parameter, Prefix, Stmt, Suffix, Var,
    },
    node::Node,
    visitors::Visitor,
};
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
    matches!(
        name,
        "onStart" | "onInput" | "onOutput" | "onButtonClick" | "onFormSubmit"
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
            | "upsertLocalLoreBook"
            | "alertNormal"
            | "alertError"
            | "alertInput"
            | "alertSelect"
            | "alertConfirm"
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

struct LuaLintAnalyzer<'a> {
    source: &'a str,
    named_edit_display: HashSet<String>,
    scopes: Vec<HashSet<String>>,
    edit_display_depth: usize,
    lints: Vec<LuaLint>,
}

impl<'a> LuaLintAnalyzer<'a> {
    fn new(source: &'a str, named_edit_display: HashSet<String>) -> Self {
        Self {
            source,
            named_edit_display,
            scopes: vec![HashSet::new()],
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

    fn pos_of<N: Node>(node: &N) -> (usize, usize) {
        node.start_position()
            .map(|p| (p.line().max(1), p.character().max(1)))
            .unwrap_or((1, 1))
    }

    fn visit_block_scoped(&mut self, block: &Block) {
        self.scopes.push(HashSet::new());
        for stmt in block.stmts() {
            self.visit_stmt(stmt);
        }
        if let Some(LastStmt::Return(ret)) = block.last_stmt() {
            for expr in ret.returns() {
                self.visit_expr(expr);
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
            self.visit_stmt(stmt);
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

    fn visit_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::LocalAssignment(la) => {
                let names: Vec<String> = la.names().iter().map(|t| t.token().to_string()).collect();
                for (idx, expr) in la.expressions().iter().enumerate() {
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
                    }
                }
                self.visit_func_body(fd.body(), is_ed);
            }
            Stmt::Assignment(assign) => {
                let vars: Vec<&Var> = assign.variables().iter().collect();
                for (idx, expr) in assign.expressions().iter().enumerate() {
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
                }
            }
            Stmt::FunctionCall(call) => self.visit_call(call),
            Stmt::Do(d) => self.visit_block_scoped(d.block()),
            Stmt::While(w) => {
                self.visit_expr(w.condition());
                self.visit_block_scoped(w.block());
            }
            Stmt::Repeat(r) => {
                self.scopes.push(HashSet::new());
                for s in r.block().stmts() {
                    self.visit_stmt(s);
                }
                self.visit_expr(r.until());
                self.scopes.pop();
            }
            Stmt::If(if_stmt) => {
                self.visit_expr(if_stmt.condition());
                self.visit_block_scoped(if_stmt.block());
                if let Some(else_ifs) = if_stmt.else_if() {
                    for ei in else_ifs {
                        self.visit_expr(ei.condition());
                        self.visit_block_scoped(ei.block());
                    }
                }
                if let Some(else_blk) = if_stmt.else_block() {
                    self.visit_block_scoped(else_blk);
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
                    self.visit_stmt(s);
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
                    self.visit_stmt(s);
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
                    let has_await_suffix = matches!(
                        sufs.get(1),
                        Some(Suffix::Call(Call::MethodCall(mc)))
                            if mc.name().token().to_string() == "await"
                    );
                    if matches!(base.as_str(), "LLM" | "axLLM") && has_await_suffix {
                        self.lints.push(LuaLint {
                            code: "lua.double-await-llm",
                            severity: Severity::Warning,
                            line,
                            column: col,
                            message: format!(
                                "바닐라 RisuAI의 {base}()는 내부적으로 이미 await하므로 ':await()'를 붙이면 런타임 오류가 발생합니다."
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
            if tok.token().to_string() == "listenEdit" {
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
    lint_analyzer.visit_block_scoped(ast.nodes());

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

pub fn try_rename_lua_var_scoped(
    code: &str,
    old_name: &str,
    new_name: &str,
    rename_chat: bool,
    rename_global: bool,
) -> Result<(String, usize), Vec<LuaSyntaxError>> {
    if code.is_empty() || (!rename_chat && !rename_global) {
        return Ok((code.to_string(), 0));
    }

    let old_toggle = format!("toggle_{old_name}");
    let new_toggle = format!("toggle_{new_name}");

    let hits =
        analyze_lua_vars(code).map_err(|errs| errs.iter().map(lua_error_location).collect::<Vec<_>>())?;
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for hit in hits {
        let Some((_, open_q, close_q)) =
            unquote_lua_literal(&code[hit.token_start..hit.token_end])
        else {
            continue;
        };
        match hit.fn_name.as_str() {
            "getChatVar" | "setChatVar" | "setChatVarChanged" if rename_chat => {
                if hit.raw_key == old_name {
                    edits.push((
                        hit.token_start,
                        hit.token_end,
                        format!("{open_q}{new_name}{close_q}"),
                    ));
                }
            }
            "getGlobalVar" if rename_global => {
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
            "getState" | "setState" | "setStateChanged" if rename_chat => {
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
        return Ok((code.to_string(), 0));
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut out = code.to_string();
    let count = edits.len();
    for (start, end, rep) in edits {
        out.replace_range(start..end, &rep);
    }
    Ok((out, count))
}

pub fn rename_lua_var(code: &str, old_name: &str, new_name: &str) -> (String, usize) {
    try_rename_lua_var_scoped(code, old_name, new_name, true, true)
        .unwrap_or_else(|_| (code.to_string(), 0))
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
        assert!(registers_lua_callbacks("function onFormSubmit(id, arg, meta) end"));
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
        script.push_str("  end\nend\nlistenEdit('editOutput', function(id, data) dispatch(id, 1); return data end)\n");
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
    fn ast_lints_cover_vanilla_risu_editdisplay_mutation_and_double_await_without_style_policing() {
        let clean_vanilla = r#"
local http = require("http")
print("debug print is valid in vanilla RisuAI and captured in simulator logs")
setBackgroundEmbedding(id, "<style>.x{}</style>")
function onOutput(id)
  sleep(id, 50):await()
  upsertLocalLoreBook(id, "memo", "saved"):await()
end
"#;
        let clean_rep = analyze_lua_detailed(clean_vanilla).unwrap();
        assert!(
            clean_rep.lints.is_empty(),
            "expected zero lints for valid vanilla RisuAI Lua, got: {:?}",
            clean_rep.lints
        );

        let buggy = r#"
function onStart(id)
  local r = LLM(id, build_prompt(id)):await()
  return r
end
local function named_display(id, text)
  setChat(id, 0, "bad")
  return text
end
listenEdit("editDisplay", named_display)
listenEdit("editDisplay", async(function(id, text)
  addChat(id, "assistant", "bad")
  alertNormal(id, "bad display interaction")
  return text
end))
"#;
        let rep = analyze_lua_detailed(buggy).unwrap();
        let codes: Vec<&str> = rep.lints.iter().map(|l| l.code).collect();
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.double-await-llm").count(),
            1,
            "LLM(id, fn(x)):await(): {:?}",
            rep.lints
        );
        assert_eq!(
            codes.iter().filter(|&&c| c == "lua.editdisplay-mutation").count(),
            3,
            "named + inline async editDisplay mutation + alertNormal: {:?}",
            rep.lints
        );
    }
}
