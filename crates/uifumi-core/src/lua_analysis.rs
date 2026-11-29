use full_moon::{
    ast::{Call, Expression, FunctionArgs, FunctionCall, Prefix, Suffix},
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

struct LuaVarCollector<'a> {
    source: &'a str,
    hits: Vec<LuaVarHit>,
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
        let Some(Expression::String(str_tok)) = arguments.iter().nth(1) else {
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

pub fn analyze_lua_vars(code: &str) -> Result<Vec<LuaVarHit>, Vec<full_moon::Error>> {
    let ast = full_moon::parse(code)?;
    let mut collector = LuaVarCollector {
        source: code,
        hits: Vec::new(),
    };
    collector.visit_ast(&ast);
    Ok(collector.hits)
}

pub fn rename_lua_var(code: &str, old_name: &str, new_name: &str) -> (String, usize) {
    if code.is_empty() {
        return (String::new(), 0);
    }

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
        r#"(\b(?:getChatVar|setChatVar|setChatVarChanged)\s*\([^,)]*,\s*['"]){esc}(['"])"#
    ))
    .unwrap();
    let mut out = lua_re
        .replace_all(code, |caps: &Captures| {
            count += 1;
            format!("{}{new_name}{}", &caps[1], &caps[2])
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
}
