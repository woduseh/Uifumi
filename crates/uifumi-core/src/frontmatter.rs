use crate::{Result, UifumiError};
use serde::{de::DeserializeOwned, Serialize};
use std::borrow::Cow;

pub fn normalize_lf(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn serialize_yaml_safe<T: Serialize>(value: &T) -> Result<String> {
    let yaml = serde_saphyr::to_string(value)?;
    if yaml.lines().any(|line| line == "---") {
        return Ok(serde_json::to_string_pretty(value)?);
    }
    Ok(yaml)
}

pub fn deserialize_yaml_safe<T: DeserializeOwned>(raw: &str) -> Result<T> {
    let no_bom = raw.trim_start_matches('\u{feff}');
    let normalized = if no_bom.contains('\r') {
        Cow::Owned(normalize_lf(no_bom))
    } else {
        Cow::Borrowed(no_bom)
    };
    let trimmed = normalized.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(parsed) = serde_json::from_str::<T>(trimmed) {
            return Ok(parsed);
        }
    }
    Ok(serde_saphyr::from_str(&normalized)?)
}

pub fn parse_frontmatter_with_flag<T: DeserializeOwned + Default>(
    raw: &str,
) -> Result<(T, String, bool)> {
    let text = normalize_lf(raw);
    let trimmed_start = text.trim_start_matches('\u{feff}');
    if trimmed_start == "---" {
        return Err(UifumiError::Format(
            "프론트매터 종료 구분선(---)을 찾을 수 없습니다.".into(),
        ));
    }
    if !trimmed_start.starts_with("---\n") {
        return Ok((T::default(), trimmed_start.to_string(), false));
    }

    let rest = &trimmed_start[4..];
    let mut offset = 0usize;
    let mut close_pos: Option<(usize, usize)> = None;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches('\n') == "---" {
            close_pos = Some((offset, offset + line.len()));
            break;
        }
        offset += line.len();
    }

    if let Some((end_idx, after_idx)) = close_pos {
        let yaml_block = &rest[..end_idx];
        let after = &rest[after_idx..];
        let body = after.strip_prefix('\n').unwrap_or(after);
        let body = body.strip_suffix('\n').unwrap_or(body);
        let meta: T = if yaml_block.trim().is_empty() {
            T::default()
        } else {
            deserialize_yaml_safe(yaml_block)?
        };
        return Ok((meta, body.to_string(), true));
    }

    Err(UifumiError::Format(
        "프론트매터 종료 구분선(---)을 찾을 수 없습니다.".into(),
    ))
}

pub fn parse_frontmatter<T: DeserializeOwned + Default>(raw: &str) -> Result<(T, String)> {
    let (meta, body, _) = parse_frontmatter_with_flag(raw)?;
    Ok((meta, body))
}

pub fn render_frontmatter<T: Serialize>(meta: &T, body: &str) -> Result<String> {
    let yaml = serialize_yaml_safe(meta)?;
    let yaml_trimmed = yaml.strip_suffix('\n').unwrap_or(&yaml);
    let body_lf = normalize_lf(body);
    if body_lf.is_empty() {
        Ok(format!("---\n{yaml_trimmed}\n---\n"))
    } else {
        Ok(format!("---\n{yaml_trimmed}\n---\n\n{body_lf}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct Meta {
        comment: String,
        insert_order: i64,
    }

    #[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
    struct TrailingMeta {
        title: String,
        tail: String,
    }

    #[test]
    fn frontmatter_roundtrip_with_colons_and_emoji() {
        let meta = Meta {
            comment: "🌏 세계관: 하늘마루 #1".into(),
            insert_order: 103,
        };
        let rendered = render_frontmatter(&meta, "본문 내용입니다.\n둘째 줄").unwrap();
        let (parsed, body): (Meta, String) = parse_frontmatter(&rendered).unwrap();
        assert_eq!(parsed, meta);
        assert_eq!(body, "본문 내용입니다.\n둘째 줄");
    }

    #[test]
    fn frontmatter_handles_huge_trailing_space_and_delimiter_scalars_in_pure_yaml() {
        let huge = format!("---\nline with trailing space \n{}\n", "a".repeat(80_000));
        let meta = Meta {
            comment: huge,
            insert_order: 1,
        };
        let rendered = render_frontmatter(&meta, "본문").unwrap();
        assert!(!rendered.starts_with("---\n{"), "expected pure YAML, not JSON fallback");
        let (parsed, body, has_fm): (Meta, String, bool) =
            parse_frontmatter_with_flag(&rendered).unwrap();
        assert!(has_fm);
        assert_eq!(parsed, meta);
        assert_eq!(body, "본문");
    }

    #[test]
    fn frontmatter_rejects_bare_delimiter_and_preserves_trailing_newlines() {
        assert!(parse_frontmatter_with_flag::<Meta>("---").is_err());
        let meta = Meta {
            comment: "newline-test".into(),
            insert_order: 10,
        };
        for sample in ["", "a", "a\n", "a\n\n", "\n", "\na\n"] {
            let rendered = render_frontmatter(&meta, sample).unwrap();
            let (parsed, body, has_fm): (Meta, String, bool) =
                parse_frontmatter_with_flag(&rendered).unwrap();
            assert!(has_fm);
            assert_eq!(parsed, meta);
            assert_eq!(body, sample, "failed for sample {sample:?}");
        }
    }

    #[test]
    fn frontmatter_and_yaml_preserve_trailing_newlines_on_last_field() {
        for tail in [
            "a\n\n",
            "a\n\n\n",
            "\n",
            "\n\n",
            " \n",
            "<d>\n{{slot}}\n</d>\n\n",
            "a\n",
            "trailing spaces   ",
            "a\n ",
            "",
        ] {
            let meta = TrailingMeta {
                title: "last-field".into(),
                tail: tail.into(),
            };
            let rendered = render_frontmatter(&meta, "body").unwrap();
            let (parsed, body, has_fm): (TrailingMeta, String, bool) =
                parse_frontmatter_with_flag(&rendered).unwrap();
            assert!(has_fm);
            assert_eq!(parsed, meta, "frontmatter failed for tail {tail:?}");
            assert_eq!(body, "body");

            let standalone = serialize_yaml_safe(&meta).unwrap();
            let parsed_yaml: TrailingMeta = deserialize_yaml_safe(&standalone).unwrap();
            assert_eq!(parsed_yaml, meta, "standalone YAML failed for tail {tail:?}");
        }
    }
}
