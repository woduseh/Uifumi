use crate::{codec_charx::normalize_zip_path, Result};
use std::{collections::HashSet, fs, io::Write, path::Path};

fn is_windows_reserved_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn sanitize_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut char_count = 0usize;
    let mut prev_sep = false;
    for ch in raw.chars() {
        let ok = ch.is_alphanumeric()
            || ('\u{AC00}'..='\u{D7A3}').contains(&ch)
            || ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{4E00}'..='\u{9FFF}').contains(&ch);
        if ok {
            out.push(ch);
            char_count += 1;
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            char_count += 1;
            prev_sep = true;
        }
        if char_count >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('_');
    let chosen = if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    };
    if is_windows_reserved_name(chosen) {
        format!("{chosen}_file")
    } else {
        chosen.to_string()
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

pub(crate) fn assign_stable_filename(
    existing_file_path: &str,
    expected_dir_prefix: &str,
    base_slug: &str,
    ext: &str,
    item_id: &str,
    used_lower: &mut HashSet<String>,
    migrate_legacy_numbered: bool,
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
                let skip_legacy = migrate_legacy_numbered && is_legacy_numbered_stem(stem);
                let key = norm_existing.to_lowercase();
                if !skip_legacy && matches_slug && !used_lower.contains(&key) {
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

pub(crate) fn assign_stable_dirname(
    existing_dir_name: &str,
    base_slug: &str,
    item_id: &str,
    fallback_counter: usize,
    used_lower: &mut HashSet<String>,
    migrate_legacy_numbered: bool,
) -> String {
    let skip_legacy = migrate_legacy_numbered && is_legacy_numbered_stem(existing_dir_name);
    if !existing_dir_name.is_empty()
        && !skip_legacy
        && (existing_dir_name == base_slug
            || existing_dir_name.starts_with(&format!("{base_slug}_")))
        && !used_lower.contains(&existing_dir_name.to_lowercase())
    {
        used_lower.insert(existing_dir_name.to_lowercase());
        return existing_dir_name.to_string();
    }

    if !used_lower.contains(&base_slug.to_lowercase()) {
        used_lower.insert(base_slug.to_lowercase());
        return base_slug.to_string();
    }

    let tok = short_id_token(item_id);
    let mut candidate = if !tok.is_empty() {
        format!("{base_slug}_{tok}")
    } else {
        format!("{base_slug}_{fallback_counter}")
    };
    let mut n = 2usize;
    while used_lower.contains(&candidate.to_lowercase()) {
        candidate = format!("{base_slug}_{n}");
        n += 1;
    }
    used_lower.insert(candidate.to_lowercase());
    candidate
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(".uifumi-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_creates_and_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sample.txt");
        write_atomic(&target, b"first version").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first version");
        write_atomic(&target, b"second version").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second version");
    }
}
