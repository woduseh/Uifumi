use crate::frontmatter::normalize_lf;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodeSection {
    pub name: String,
    pub content: String,
}

fn lua_inline_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^-{2,3}\s*={3,}\s+(.+?)\s+={3,}\s*$").unwrap())
}

fn lua_standalone_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^-{2,3}\s*={6,}\s*$").unwrap())
}

fn lua_comment_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^--\s*(.+)$").unwrap())
}

pub fn detect_lua_section(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if let Some(cap) = lua_inline_re().captures(trimmed) {
        return Some(cap[1].trim().to_string());
    }
    if lua_standalone_re().is_match(trimmed) {
        return Some(String::new());
    }
    None
}

pub fn parse_lua_sections(code: &str) -> Vec<CodeSection> {
    let normalized = normalize_lf(code);
    if normalized.trim().is_empty() {
        return Vec::new();
    }

    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut sections: Vec<CodeSection> = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_lines: Vec<&str> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        if let Some(sec_name) = detect_lua_section(line) {
            if let Some(prev) = current_name.take() {
                sections.push(CodeSection {
                    name: prev,
                    content: current_lines.join("\n").trim().to_string(),
                });
            }
            if sec_name.is_empty() {
                let next_trimmed = lines.get(i + 1).map(|l| l.trim()).unwrap_or("");
                if detect_lua_section(next_trimmed).is_none() {
                    if let Some(cap) = lua_comment_re().captures(next_trimmed) {
                        current_name = Some(cap[1].trim().to_string());
                        i += 1;
                        if let Some(close_line) = lines.get(i + 1) {
                            if detect_lua_section(close_line).is_some() {
                                i += 1;
                            }
                        }
                    } else {
                        current_name = Some(format!("section_{}", sections.len()));
                    }
                } else {
                    current_name = Some(format!("section_{}", sections.len()));
                }
            } else {
                if let Some(next_line) = lines.get(i + 1) {
                    if matches!(detect_lua_section(next_line), Some(ref s) if s.is_empty()) {
                        i += 1;
                    }
                }
                current_name = Some(sec_name);
            }
            current_lines.clear();
        } else {
            current_lines.push(line);
        }
        i += 1;
    }

    if let Some(prev) = current_name {
        sections.push(CodeSection {
            name: prev,
            content: current_lines.join("\n").trim().to_string(),
        });
    }

    if sections.is_empty() {
        sections.push(CodeSection {
            name: "main".to_string(),
            content: normalized.trim().to_string(),
        });
    }

    sections
}

pub fn combine_lua_sections(sections: &[CodeSection]) -> String {
    if sections.is_empty() {
        return String::new();
    }
    if sections.len() == 1 && sections[0].name == "main" {
        return sections[0].content.clone();
    }
    sections
        .iter()
        .map(|s| format!("-- ===== {} =====\n{}", s.name, s.content))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_sections_roundtrip() {
        let src = "-- ===== State =====\nlocal x = 1\n\n-- ===== UI =====\nlocal y = 2";
        let parsed = parse_lua_sections(src);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "State");
        assert_eq!(parsed[1].name, "UI");
        assert_eq!(combine_lua_sections(&parsed), src);
    }
}
