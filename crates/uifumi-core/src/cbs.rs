use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CbsIssue {
    pub code: String,
    pub severity: Severity,
    pub line: usize,
    pub column: usize,
    pub name: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VarUsage {
    pub name: String,
    pub scope: String,
    pub access: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Default)]
pub struct CbsTextAnalysis {
    pub issues: Vec<CbsIssue>,
    pub usages: Vec<VarUsage>,
}

fn line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let prefix = &text[..byte_offset.min(text.len())];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let last_nl = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let col = prefix[last_nl..].chars().count() + 1;
    (line, col)
}

fn normalize_fn(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .flat_map(|c| c.to_lowercase())
        .collect()
}

pub fn analyze_cbs(text: &str) -> CbsTextAnalysis {
    let mut issues = Vec::new();
    let mut usages = Vec::new();
    let bytes = text.as_bytes();
    let len = bytes.len();

    let mut i = 0;
    let mut block_stack: Vec<(String, usize)> = Vec::new();

    while i + 1 < len {
        if bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let open_pos = i;
            if i + 3 < len && bytes[i + 2] == b'/' && bytes[i + 3] == b'/' {
                let mut depth = 1usize;
                let mut j = i + 2;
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
                if depth > 0 {
                    let (line, column) = line_col(text, open_pos);
                    issues.push(CbsIssue {
                        code: "cbs.unclosed-call".into(),
                        severity: Severity::Error,
                        line,
                        column,
                        name: Some("//".into()),
                        message: "CBS 주석({{// ...)이 닫히지 않았습니다.".into(),
                    });
                    break;
                }
                i = j;
                continue;
            }

            let mut depth = 1usize;
            let mut j = i + 2;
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

            if depth > 0 {
                let (line, column) = line_col(text, open_pos);
                issues.push(CbsIssue {
                    code: "cbs.unclosed-call".into(),
                    severity: Severity::Error,
                    line,
                    column,
                    name: None,
                    message: "열린 {{ 표현식이 }}로 닫히지 않았습니다.".into(),
                });
                break;
            }

            let inner = &text[open_pos + 2..j - 2];
            let trimmed = inner.trim();
            let (line, column) = line_col(text, open_pos);

            if trimmed.starts_with('/') {
                if block_stack.pop().is_none() {
                    issues.push(CbsIssue {
                        code: "cbs.stray-closer".into(),
                        severity: Severity::Error,
                        line,
                        column,
                        name: Some(trimmed.to_string()),
                        message: "대응하는 시작 블록 없이 닫는 태그가 등장했습니다.".into(),
                    });
                }
            } else if trimmed == ":else" || trimmed.starts_with(":else ") {
                let in_when = block_stack
                    .last()
                    .map(|(k, _)| k == "when")
                    .unwrap_or(false);
                if !in_when {
                    issues.push(CbsIssue {
                        code: "cbs.else-outside-when".into(),
                        severity: Severity::Warning,
                        line,
                        column,
                        name: Some(":else".into()),
                        message: "{{:else}}는 {{#when}} 블록 안에서만 의미가 있습니다.".into(),
                    });
                }
            } else if let Some(after_hash) = trimmed.strip_prefix('#') {
                let head = after_hash
                    .split(|c: char| c.is_whitespace() || c == ':')
                    .next()
                    .unwrap_or("");
                let norm = normalize_fn(head);
                if matches!(
                    norm.as_str(),
                    "if" | "ifpure"
                        | "when"
                        | "pure"
                        | "puredisplay"
                        | "code"
                        | "escape"
                        | "each"
                        | "func"
                ) {
                    block_stack.push((norm.clone(), open_pos));
                    if norm == "if" || norm == "ifpure" {
                        issues.push(CbsIssue {
                            code: "cbs.deprecated-function".into(),
                            severity: Severity::Warning,
                            line,
                            column,
                            name: Some(format!("#{head}")),
                            message: "구형 {{#if}} 대신 {{#when}} 사용을 권장합니다.".into(),
                        });
                    }
                }
                extract_nested_vars(after_hash, text, open_pos, &mut usages);
            } else {
                inspect_call(trimmed, line, column, &mut usages);
                if inner.contains("{{") {
                    let sub = analyze_cbs(inner);
                    for u in sub.usages {
                        usages.push(VarUsage {
                            line: line + u.line - 1,
                            ..u
                        });
                    }
                }
            }

            i = j;
        } else {
            i += 1;
        }
    }

    for (kind, pos) in block_stack {
        let (line, column) = line_col(text, pos);
        issues.push(CbsIssue {
            code: "cbs.unclosed-block".into(),
            severity: Severity::Error,
            line,
            column,
            name: Some(format!("#{kind}")),
            message: format!("{{{{#{kind}}}}} 블록이 {{{{/}}}}로 닫히지 않았습니다."),
        });
    }

    CbsTextAnalysis { issues, usages }
}

fn inspect_call(trimmed: &str, line: usize, column: usize, usages: &mut Vec<VarUsage>) {
    if let Some((raw_fn, raw_args)) = trimmed.split_once("::") {
        let func = normalize_fn(raw_fn);
        let first_arg = raw_args.split("::").next().unwrap_or("").trim();
        if first_arg.is_empty() || first_arg.contains("{{") {
            return;
        }
        let meta = match func.as_str() {
            "getvar" | "var" => Some(("chat", "read")),
            "setvar" | "setdefaultvar" => Some(("chat", "write")),
            "addvar" => Some(("chat", "update")),
            "gettempvar" | "tempvar" => Some(("temp", "read")),
            "settempvar" => Some(("temp", "write")),
            "getglobalvar" => Some(("global", "read")),
            _ => None,
        };
        if let Some((scope, access)) = meta {
            usages.push(VarUsage {
                name: first_arg.to_string(),
                scope: scope.to_string(),
                access: access.to_string(),
                line,
                column,
            });
        }
    }
}

fn extract_nested_vars(expr: &str, _full: &str, _open_pos: usize, usages: &mut Vec<VarUsage>) {
    if expr.contains("{{") {
        let sub = analyze_cbs(expr);
        usages.extend(sub.usages);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_unclosed_block_and_vars() {
        let src = "{{setvar::hp::100}}\n{{#when::{{getvar::hp}}}}\n안녕";
        let res = analyze_cbs(src);
        assert!(res.issues.iter().any(|i| i.code == "cbs.unclosed-block"));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "hp" && u.access == "write"));
        assert!(res
            .usages
            .iter()
            .any(|u| u.name == "hp" && u.access == "read"));
    }
}
