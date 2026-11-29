use crate::frontmatter::normalize_lf;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CodeSection {
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub explicit_header: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leading_sep: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_header_sep: Option<String>,
}

fn lua_inline_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^-{2,3}\s*={3,}\s+(.+?)\s+={3,}\s*$").unwrap())
}

pub fn detect_lua_section(line: &str) -> Option<String> {
    let trimmed = line.trim();
    lua_inline_re()
        .captures(trimmed)
        .map(|cap| cap[1].trim().to_string())
}

fn split_trimmed_with_margins(body: &str) -> (String, String, String) {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return (body.to_string(), String::new(), String::new());
    }
    let start = body.find(trimmed).unwrap_or(0);
    let end = start + trimmed.len();
    (
        body[..start].to_string(),
        trimmed.to_string(),
        body[end..].to_string(),
    )
}

pub fn parse_lua_sections(code: &str) -> Vec<CodeSection> {
    let normalized = normalize_lf(code);
    if normalized.trim().is_empty() {
        return Vec::new();
    }

    let trimmed_all = normalized.trim();
    let lines: Vec<&str> = trimmed_all.split('\n').collect();

    struct RawSec<'a> {
        name: String,
        explicit_header: bool,
        raw_header_line: Option<String>,
        lines: Vec<&'a str>,
    }

    let mut raw_sections: Vec<RawSec<'_>> = Vec::new();
    let mut current: Option<RawSec<'_>> = None;
    let mut prelude_lines: Vec<&str> = Vec::new();

    for line in lines {
        if let Some(sec_name) = detect_lua_section(line) {
            if let Some(prev) = current.take() {
                raw_sections.push(prev);
            } else if !prelude_lines.join("\n").trim().is_empty() {
                raw_sections.push(RawSec {
                    name: "main".to_string(),
                    explicit_header: false,
                    raw_header_line: None,
                    lines: std::mem::take(&mut prelude_lines),
                });
            }
            current = Some(RawSec {
                name: sec_name,
                explicit_header: true,
                raw_header_line: Some(line.to_string()),
                lines: Vec::new(),
            });
        } else if let Some(ref mut cur) = current {
            cur.lines.push(line);
        } else {
            prelude_lines.push(line);
        }
    }

    if let Some(prev) = current {
        raw_sections.push(prev);
    }

    if raw_sections.is_empty() {
        return vec![CodeSection {
            name: "main".to_string(),
            content: trimmed_all.to_string(),
            explicit_header: false,
            raw_header: None,
            leading_sep: None,
            after_header_sep: None,
        }];
    }

    let mut sections: Vec<CodeSection> = Vec::with_capacity(raw_sections.len());
    let mut pending_trailing = String::new();

    for (idx, raw) in raw_sections.into_iter().enumerate() {
        let joined = raw.lines.join("\n");
        let (lead, content, trail) = split_trimmed_with_margins(&joined);

        let default_header = format!("-- ===== {} =====", raw.name);
        let raw_header = raw.raw_header_line.filter(|h| h != &default_header);

        let leading_sep = if idx == 0 {
            None
        } else {
            let sep = format!("{pending_trailing}\n");
            if sep == "\n\n" {
                None
            } else {
                Some(sep)
            }
        };

        let after_header_sep = if !raw.explicit_header {
            None
        } else if content.is_empty() {
            if lead.is_empty() {
                Some(String::new())
            } else {
                Some(format!("\n{lead}"))
            }
        } else {
            let sep = format!("\n{lead}");
            if sep == "\n" {
                None
            } else {
                Some(sep)
            }
        };

        pending_trailing = if content.is_empty() && raw.explicit_header {
            String::new()
        } else {
            trail
        };

        sections.push(CodeSection {
            name: raw.name,
            content,
            explicit_header: raw.explicit_header,
            raw_header,
            leading_sep,
            after_header_sep,
        });
    }

    sections
}

pub fn combine_lua_sections(sections: &[CodeSection]) -> String {
    if sections.is_empty() {
        return String::new();
    }
    if sections.len() == 1 && !sections[0].explicit_header && sections[0].name == "main" {
        return sections[0].content.clone();
    }

    let mut out = String::new();
    for (idx, s) in sections.iter().enumerate() {
        if idx > 0 {
            let sep = s.leading_sep.as_deref().unwrap_or("\n\n");
            out.push_str(sep);
        }
        if idx == 0 && !s.explicit_header && s.name == "main" {
            out.push_str(&s.content);
        } else {
            let default_header = format!("-- ===== {} =====", s.name);
            let header = s.raw_header.as_deref().unwrap_or(&default_header);
            out.push_str(header);
            let after = s.after_header_sep.as_deref().unwrap_or("\n");
            out.push_str(after);
            out.push_str(&s.content);
        }
    }
    out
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
        assert!(parsed[0].explicit_header);
        assert!(parsed[0].raw_header.is_none());
        assert!(parsed[1].leading_sep.is_none());
        assert_eq!(parsed[1].name, "UI");
        assert_eq!(combine_lua_sections(&parsed), src);
    }

    #[test]
    fn preserves_explicit_main_header_custom_delimiters_and_decorative_banners() {
        let single_explicit = "-- ===== main =====\nlocal x = 1";
        let parsed = parse_lua_sections(single_explicit);
        assert_eq!(parsed.len(), 1);
        assert!(parsed[0].explicit_header);
        assert_eq!(combine_lua_sections(&parsed), single_explicit);

        let double_main = "-- ===== main =====\n-- ===== main =====\nlocal z = 3";
        let parsed_double = parse_lua_sections(double_main);
        assert_eq!(combine_lua_sections(&parsed_double), double_main);

        let wide_headers =
            "--[[\n * intro\n]]\n\n-- ========== 기본 설정 ==========\nlocal a = 1\n\n\n-- ========== UI ==========\nlocal b = 2";
        let parsed_wide = parse_lua_sections(wide_headers);
        assert_eq!(combine_lua_sections(&parsed_wide), wide_headers);

        let banner = "-- ==============================\n-- [통합 스크립트]\nlocal y = 2";
        let parsed_banner = parse_lua_sections(banner);
        assert_eq!(parsed_banner.len(), 1);
        assert!(!parsed_banner[0].explicit_header);
        assert_eq!(combine_lua_sections(&parsed_banner), banner);
    }
}
