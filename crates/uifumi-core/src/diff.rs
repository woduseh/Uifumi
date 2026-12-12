use crate::{
    sha256_file_hex, sha256_hex,
    workspace::{load_raw_sidecar, load_workspace, materialize_workspace_files, unpack_to_dir, ArtifactKind},
    Result, UifumiError,
};
use serde::{Deserialize, Serialize};
use similar::{ChangeTag, TextDiff};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum DiffStatus {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DiffFileEntry {
    pub path: String,
    pub status: DiffStatus,
    pub kind: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub size_delta: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub unified_diff: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct DiffReport {
    pub left_label: String,
    pub right_label: String,
    pub left_kind: ArtifactKind,
    pub right_kind: ArtifactKind,
    pub added_count: usize,
    pub removed_count: usize,
    pub modified_count: usize,
    pub unchanged_count: usize,
    pub files: Vec<DiffFileEntry>,
}

struct NormalizedTarget {
    kind: ArtifactKind,
    text_files: BTreeMap<String, Vec<u8>>,
    asset_hashes: BTreeMap<String, (String, u64)>,
}

fn load_normalized(target: &Path) -> Result<NormalizedTarget> {
    if !target.exists() {
        return Err(UifumiError::Format(format!(
            "비교 대상을 찾을 수 없습니다: {}",
            target.display()
        )));
    }
    let _stage = if target.is_dir() {
        None
    } else {
        let guard = tempfile::Builder::new().prefix("uifumi_diff_").tempdir()?;
        unpack_to_dir(target, guard.path())?;
        Some(guard)
    };
    let workspace_dir = _stage.as_ref().map(|g| g.path()).unwrap_or(target);

    let doc = load_workspace(workspace_dir)?;
    let raw = load_raw_sidecar(workspace_dir)?;
    let mut text_files = materialize_workspace_files(&doc)?;
    text_files.insert(
        ".uifumi/raw.json".to_string(),
        serde_json::to_vec_pretty(&raw.diff_metadata(&doc))?,
    );
    let mut asset_hashes = BTreeMap::new();
    for a in &doc.assets {
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        asset_hashes.insert(a.path.clone(), (sha256_file_hex(&full)?, a.size_bytes));
    }
    for extra in raw.charx_extras() {
        let file = extra?;
        asset_hashes.insert(
            format!("extra:{}", file.path),
            (sha256_hex(&file.data), file.data.len() as u64),
        );
    }
    for (i, embedded) in raw.embedded_assets().enumerate() {
        let bytes = embedded?;
        asset_hashes.insert(
            format!("module.risum[{i}]"),
            (sha256_hex(&bytes), bytes.len() as u64),
        );
    }
    Ok(NormalizedTarget {
        kind: doc.kind,
        text_files,
        asset_hashes,
    })
}

fn compute_unified_diff(left_text: &str, right_text: &str, max_lines: usize) -> String {
    let diff = TextDiff::from_lines(left_text, right_text);
    let mut lines: Vec<String> = Vec::new();
    for group in diff.grouped_ops(3) {
        let Some(first) = group.first() else {
            continue;
        };
        let Some(last) = group.last() else {
            continue;
        };
        let a_start_0 = first.old_range().start;
        let a_count = last.old_range().end - a_start_0;
        let b_start_0 = first.new_range().start;
        let b_count = last.new_range().end - b_start_0;
        let a_start = if a_count == 0 { a_start_0 } else { a_start_0 + 1 };
        let b_start = if b_count == 0 { b_start_0 } else { b_start_0 + 1 };
        lines.push(format!("@@ -{a_start},{a_count} +{b_start},{b_count} @@"));
        for op in group {
            for change in diff.iter_changes(&op) {
                if lines.len() >= max_lines {
                    lines.push("... (diff가 길어 이하 생략되었습니다)".into());
                    return lines.join("\n");
                }
                let sign = match change.tag() {
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                    ChangeTag::Equal => ' ',
                };
                let text = change.value().trim_end_matches(['\r', '\n']);
                lines.push(format!("{sign}{text}"));
            }
        }
    }
    lines.join("\n")
}

pub fn diff_targets(left: &Path, right: &Path) -> Result<DiffReport> {
    let l = load_normalized(left)?;
    let r = load_normalized(right)?;

    let mut files = Vec::new();
    let mut added_count = 0usize;
    let mut removed_count = 0usize;
    let mut modified_count = 0usize;
    let mut unchanged_count = 0usize;

    let all_text_keys: BTreeSet<String> = l
        .text_files
        .keys()
        .chain(r.text_files.keys())
        .cloned()
        .collect();

    for key in all_text_keys {
        match (l.text_files.get(&key), r.text_files.get(&key)) {
            (None, Some(rb)) => {
                added_count += 1;
                let right_str = String::from_utf8_lossy(rb);
                files.push(DiffFileEntry {
                    path: key,
                    status: DiffStatus::Added,
                    kind: "text".into(),
                    size_delta: rb.len() as i64,
                    unified_diff: Some(compute_unified_diff("", &right_str, 400)),
                });
            }
            (Some(lb), None) => {
                removed_count += 1;
                let left_str = String::from_utf8_lossy(lb);
                files.push(DiffFileEntry {
                    path: key,
                    status: DiffStatus::Removed,
                    kind: "text".into(),
                    size_delta: -(lb.len() as i64),
                    unified_diff: Some(compute_unified_diff(&left_str, "", 400)),
                });
            }
            (Some(lb), Some(rb)) => {
                if lb == rb {
                    unchanged_count += 1;
                } else {
                    modified_count += 1;
                    let left_str = String::from_utf8_lossy(lb);
                    let right_str = String::from_utf8_lossy(rb);
                    files.push(DiffFileEntry {
                        path: key,
                        status: DiffStatus::Modified,
                        kind: "text".into(),
                        size_delta: rb.len() as i64 - lb.len() as i64,
                        unified_diff: Some(compute_unified_diff(&left_str, &right_str, 400)),
                    });
                }
            }
            (None, None) => {}
        }
    }

    let all_asset_keys: BTreeSet<String> = l
        .asset_hashes
        .keys()
        .chain(r.asset_hashes.keys())
        .cloned()
        .collect();

    for key in all_asset_keys {
        match (l.asset_hashes.get(&key), r.asset_hashes.get(&key)) {
            (None, Some((_, rsize))) => {
                added_count += 1;
                files.push(DiffFileEntry {
                    path: key,
                    status: DiffStatus::Added,
                    kind: "asset".into(),
                    size_delta: *rsize as i64,
                    unified_diff: None,
                });
            }
            (Some((_, lsize)), None) => {
                removed_count += 1;
                files.push(DiffFileEntry {
                    path: key,
                    status: DiffStatus::Removed,
                    kind: "asset".into(),
                    size_delta: -(*lsize as i64),
                    unified_diff: None,
                });
            }
            (Some((lh, lsize)), Some((rh, rsize))) => {
                if lh == rh {
                    unchanged_count += 1;
                } else {
                    modified_count += 1;
                    files.push(DiffFileEntry {
                        path: key,
                        status: DiffStatus::Modified,
                        kind: "asset".into(),
                        size_delta: *rsize as i64 - *lsize as i64,
                        unified_diff: None,
                    });
                }
            }
            (None, None) => {}
        }
    }

    Ok(DiffReport {
        left_label: left.display().to_string(),
        right_label: right.display().to_string(),
        left_kind: l.kind,
        right_kind: r.kind,
        added_count,
        removed_count,
        modified_count,
        unchanged_count,
        files,
    })
}

pub fn format_diff_report_text(report: &DiffReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Uifumi Diff: {} -> {}\n",
        report.left_label, report.right_label
    ));
    out.push_str(&format!(
        "요약: 추가 {}, 수정 {}, 삭제 {}, 변경 없음 {}\n",
        report.added_count, report.modified_count, report.removed_count, report.unchanged_count
    ));
    for f in &report.files {
        let tag = match f.status {
            DiffStatus::Added => "A",
            DiffStatus::Modified => "M",
            DiffStatus::Removed => "D",
        };
        out.push_str(&format!("\n[{tag}] {} ({}, {:+} B)\n", f.path, f.kind, f.size_delta));
        if let Some(ref ud) = f.unified_diff {
            if !ud.is_empty() {
                out.push_str(ud);
                out.push('\n');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{init_workspace, pack_from_dir, save_workspace, LorebookItem};
    use std::fs;

    #[test]
    fn diffs_two_charx_archives_detecting_lore_edit_and_added_asset() {
        let stage = tempfile::tempdir().unwrap();
        let root = stage.path();
        let ws = root.join("ws");
        let v1 = root.join("v1.charx");
        let v2 = root.join("v2.charx");

        init_workspace(&ws, ArtifactKind::Charx, "DiffBot").unwrap();
        let mut doc = load_workspace(&ws).unwrap();
        doc.lorebook.push(LorebookItem {
            id: "l1".into(),
            comment: "World".into(),
            keys: "world".into(),
            insert_order: 100,
            mode: "normal".into(),
            position: "before_char".into(),
            probability: 100,
            content: "Line A\nLine B\n".into(),
            ..Default::default()
        });
        save_workspace(&ws, &doc).unwrap();
        pack_from_dir(&ws, &v1).unwrap();

        doc.lorebook[0].content = "Line A\nLine B updated\n".into();
        save_workspace(&ws, &doc).unwrap();
        fs::create_dir_all(ws.join("assets").join("other")).unwrap();
        fs::write(ws.join("assets").join("other").join("smile.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        pack_from_dir(&ws, &v2).unwrap();

        let report = diff_targets(&v1, &v2).unwrap();
        let lore_diff = report
            .files
            .iter()
            .find(|f| f.path.eq_ignore_ascii_case("lorebook/world.md"))
            .unwrap_or_else(|| panic!("lorebook diff expected, got: {:?}", report.files));
        assert_eq!(lore_diff.status, DiffStatus::Modified);
        let ud = lore_diff.unified_diff.as_deref().unwrap_or("");
        assert!(ud.contains("-Line B"));
        assert!(ud.contains("+Line B updated"));

        let asset_diff = report
            .files
            .iter()
            .find(|f| f.kind == "asset" && f.path.ends_with("smile.png"))
            .expect("added asset diff expected");
        assert_eq!(asset_diff.status, DiffStatus::Added);
        assert_eq!(report.added_count, 1);
    }

    #[test]
    fn large_file_diff_emits_localized_hunks_without_collapsing() {
        let mut left_lines: Vec<String> = (1..=650).map(|i| format!("line {i}")).collect();
        let mut right_lines = left_lines.clone();
        left_lines[10] = "old early".into();
        right_lines[10] = "new early".into();
        right_lines[600] = "changed late".into();
        let left = left_lines.join("\n") + "\n";
        let right = right_lines.join("\n") + "\n";

        let ud = compute_unified_diff(&left, &right, 400);
        let hunks: Vec<&str> = ud.lines().filter(|l| l.starts_with("@@ ")).collect();
        assert_eq!(hunks.len(), 2, "expected 2 localized hunks, got:\n{ud}");
        assert!(ud.contains("-old early"));
        assert!(ud.contains("+new early"));
        assert!(ud.contains("-line 601"));
        assert!(ud.contains("+changed late"));
    }
}
