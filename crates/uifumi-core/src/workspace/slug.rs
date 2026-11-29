use crate::{codec_charx::normalize_zip_path, Result};
use std::{collections::HashSet, fs, path::Path};

pub fn sanitize_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        let ok = ch.is_alphanumeric()
            || ('\u{AC00}'..='\u{D7A3}').contains(&ch)
            || ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{4E00}'..='\u{9FFF}').contains(&ch);
        if ok {
            out.push(ch);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

fn is_synthetic_sequential_id(id: &str) -> bool {
    for prefix in ["lore_", "prompt_", "rx_", "g_", "lua_", "trig_"] {
        if let Some(rest) = id.strip_prefix(prefix) {
            if !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '_' || c == 's')
            {
                return true;
            }
        }
    }
    false
}

pub(crate) fn short_id_token(id: &str) -> String {
    if is_synthetic_sequential_id(id) {
        return String::new();
    }
    let clean: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if clean.len() <= 8 {
        clean
    } else {
        clean[clean.len() - 8..].to_string()
    }
}

pub(crate) fn is_legacy_numbered_stem(stem: &str) -> bool {
    let bytes = stem.as_bytes();
    if bytes.len() == 3 && bytes.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if bytes.len() >= 4 && bytes[0..3].iter().all(|b| b.is_ascii_digit()) && bytes[3] == b'_' {
        return true;
    }
    if bytes.len() >= 3 && bytes[0..2].iter().all(|b| b.is_ascii_digit()) && bytes[2] == b'_' {
        return true;
    }
    false
}

/// Assigns a stable filename without numeric prefixes while preventing
/// case-insensitive collisions on Windows NTFS.
pub(crate) fn assign_stable_filename(
    existing_file_path: &str,
    expected_dir_prefix: &str,
    base_slug: &str,
    ext: &str,
    item_id: &str,
    used_lower: &mut HashSet<String>,
) -> String {
    let norm_existing = normalize_zip_path(existing_file_path);
    if !norm_existing.is_empty() {
        let maybe_name = if expected_dir_prefix.is_empty() {
            (!norm_existing.contains('/')).then_some(norm_existing.as_str())
        } else {
            let prefix = format!("{expected_dir_prefix}/");
            norm_existing
                .strip_prefix(&prefix)
                .filter(|rest| !rest.contains('/'))
        };
        if let Some(fname) = maybe_name {
            let suffix = format!(".{ext}");
            if let Some(stem) = fname.strip_suffix(&suffix) {
                let matches_slug =
                    stem == base_slug || stem.starts_with(&format!("{base_slug}_"));
                let key = norm_existing.to_lowercase();
                if !is_legacy_numbered_stem(stem) && matches_slug && !used_lower.contains(&key) {
                    used_lower.insert(key);
                    return fname.to_string();
                }
            }
        }
    }

    let make_key = |fname: &str| {
        if expected_dir_prefix.is_empty() {
            fname.to_lowercase()
        } else {
            format!("{expected_dir_prefix}/{fname}").to_lowercase()
        }
    };

    let primary = format!("{base_slug}.{ext}");
    let primary_key = make_key(&primary);
    if !used_lower.contains(&primary_key) {
        used_lower.insert(primary_key);
        return primary;
    }

    let tok = short_id_token(item_id);
    if !tok.is_empty() {
        let candidate = format!("{base_slug}_{tok}.{ext}");
        let cand_key = make_key(&candidate);
        if !used_lower.contains(&cand_key) {
            used_lower.insert(cand_key);
            return candidate;
        }
    }

    let mut counter = 2usize;
    loop {
        let candidate = format!("{base_slug}_{counter}.{ext}");
        let cand_key = make_key(&candidate);
        if !used_lower.contains(&cand_key) {
            used_lower.insert(cand_key);
            return candidate;
        }
        counter += 1;
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("part")
    ));
    fs::write(&tmp, bytes)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)?;
    Ok(())
}
