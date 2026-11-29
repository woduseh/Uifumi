use crate::{Result, UifumiError};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

pub const YAML_SAFE_SCALAR_LIMIT: usize = 16_384;

pub fn normalize_lf(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn needs_json_yaml_fallback(val: &Value) -> bool {
    match val {
        Value::String(s) => {
            s.len() > YAML_SAFE_SCALAR_LIMIT
                || s.contains(" \n")
                || s.contains("\t\n")
                || s.contains("\n---")
                || (s.contains('\n') && (s.ends_with(' ') || s.ends_with('\t') || s.ends_with('\n')))
        }
        Value::Array(arr) => arr.iter().any(needs_json_yaml_fallback),
        Value::Object(map) => map.values().any(needs_json_yaml_fallback),
        _ => false,
    }
}

pub fn serialize_yaml_safe<T: Serialize>(value: &T) -> Result<String> {
    let json_val = serde_json::to_value(value)?;
    let compact = serde_json::to_string(&json_val)?;
    if compact.len() > YAML_SAFE_SCALAR_LIMIT || needs_json_yaml_fallback(&json_val) {
        return Ok(serde_json::to_string_pretty(&json_val)?);
    }
    Ok(serde_yml::to_string(value)?)
}

pub fn deserialize_yaml_safe<T: DeserializeOwned>(raw: &str) -> Result<T> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(parsed) = serde_json::from_str::<T>(trimmed) {
            return Ok(parsed);
        }
    }
    Ok(serde_yml::from_str(raw)?)
}

pub fn parse_frontmatter_with_flag<T: DeserializeOwned + Default>(
    raw: &str,
) -> Result<(T, String, bool)> {
    let text = normalize_lf(raw);
    let trimmed_start = text.trim_start_matches('\u{feff}');
    if !trimmed_start.starts_with("---\n") && trimmed_start != "---" {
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
    let yaml_trimmed = yaml.trim_end_matches('\n');
    let body_lf = normalize_lf(body);
    if body_lf.is_empty() {
        Ok(format!("---\n{yaml_trimmed}\n---\n"))
    } else if body_lf.ends_with('\n') {
        Ok(format!("---\n{yaml_trimmed}\n---\n\n{body_lf}"))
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

    #[test]
    fn frontmatter_roundtrip_with_colons_and_emoji() {
        let meta = Meta {
            comment: "🌏 세계관: 하늘마루 #1".into(),
            insert_order: 103,
        };
        let rendered = render_frontmatter(&meta, "본문 내용입니다.\n둘째 줄").unwrap();
        let (parsed, body): (Meta, String) = parse_frontmatter(&rendered).unwrap();
        assert_eq!(parsed, meta);
        assert_eq!(body.trim_end(), "본문 내용입니다.\n둘째 줄");
    }

    #[test]
    fn frontmatter_handles_huge_and_trailing_space_scalars_without_libyml_panic() {
        let huge = format!("---\nline with trailing space \n{}\n", "a".repeat(80_000));
        let meta = Meta {
            comment: huge,
            insert_order: 1,
        };
        let rendered = render_frontmatter(&meta, "본문").unwrap();
        let (parsed, body, has_fm): (Meta, String, bool) =
            parse_frontmatter_with_flag(&rendered).unwrap();
        assert!(has_fm);
        assert_eq!(parsed, meta);
        assert_eq!(body.trim_end(), "본문");
    }
}
