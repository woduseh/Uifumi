use crate::{Result, UifumiError};
use serde::{de::DeserializeOwned, Serialize};

pub fn normalize_lf(input: &str) -> String {
    input.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn parse_frontmatter<T: DeserializeOwned + Default>(raw: &str) -> Result<(T, String)> {
    let text = normalize_lf(raw);
    let trimmed_start = text.trim_start_matches('\u{feff}');
    if !trimmed_start.starts_with("---\n") && trimmed_start != "---" {
        return Ok((T::default(), trimmed_start.to_string()));
    }

    let rest = &trimmed_start[4..];
    if let Some(end_idx) = rest.find("\n---") {
        let yaml_block = &rest[..end_idx];
        let after = &rest[end_idx + 4..];
        let body = after
            .strip_prefix('\n')
            .unwrap_or(after)
            .strip_prefix('\n')
            .unwrap_or(after.strip_prefix('\n').unwrap_or(after));
        let meta: T = if yaml_block.trim().is_empty() {
            T::default()
        } else {
            serde_yml::from_str(yaml_block)?
        };
        return Ok((meta, body.to_string()));
    }

    Err(UifumiError::Format(
        "프론트매터 종료 구분선(---)을 찾을 수 없습니다.".into(),
    ))
}

pub fn render_frontmatter<T: Serialize>(meta: &T, body: &str) -> Result<String> {
    let yaml = serde_yml::to_string(meta)?;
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
}
