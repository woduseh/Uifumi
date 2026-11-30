use super::{
    client::{extract_origin, validate_path_segment},
    get_uimori_link,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriDeepLink {
    pub base_url: String,
    pub resource_kind: String,
    pub target_id: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub title: Option<String>,
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = (bytes[i + 1] as char).to_digit(16)?;
                let lo = (bytes[i + 2] as char).to_digit(16)?;
                out.push(((hi << 4) | lo) as u8);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

pub fn parse_uifumi_uri(raw: &str) -> Option<UimoriDeepLink> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("uifumi://")
        .or_else(|| trimmed.strip_prefix("UIFUMI://"))?;
    let (action_part, query) = rest.split_once('?')?;
    if !action_part.trim_end_matches('/').eq_ignore_ascii_case("open") {
        return None;
    }

    let mut url: Option<String> = None;
    let mut kind: Option<String> = None;
    let mut id: Option<String> = None;
    let mut title: Option<String> = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let decoded = percent_decode(v)?;
        match k {
            "url" => url = Some(decoded),
            "kind" => kind = Some(decoded),
            "id" => id = Some(decoded),
            "title" => {
                let t = decoded.trim().to_string();
                if !t.is_empty() {
                    title = Some(t);
                }
            }
            _ => {}
        }
    }

    let base_url = extract_origin(url.as_deref()?).ok()?;
    let resource_kind = kind?;
    if resource_kind != "content" && resource_kind != "prompt-preset" {
        return None;
    }
    let target_id = id?;
    validate_path_segment(&target_id, "Uimori 대상").ok()?;

    Some(UimoriDeepLink {
        base_url,
        resource_kind,
        target_id,
        title,
    })
}

pub fn find_linked_workspace(
    search_roots: &[PathBuf],
    base_url: &str,
    resource_kind: &str,
    target_id: &str,
) -> Option<PathBuf> {
    let norm_base = base_url.trim().trim_end_matches('/');
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();

    for root in search_roots {
        if root.join("uifumi.yaml").is_file() {
            if seen.insert(root.clone()) {
                candidates.push(root.clone());
            }
        } else if root.is_dir() {
            if let Ok(entries) = fs::read_dir(root) {
                for entry in entries.flatten() {
                    let child = entry.path();
                    if child.join("uifumi.yaml").is_file() && seen.insert(child.clone()) {
                        candidates.push(child);
                    }
                }
            }
        }
    }

    for dir in candidates {
        if let Some(link) = get_uimori_link(&dir) {
            if link.base_url.trim().trim_end_matches('/') == norm_base
                && link.resource_kind == resource_kind
                && link.target_id == target_id
            {
                return Some(dir);
            }
        }
    }
    None
}

