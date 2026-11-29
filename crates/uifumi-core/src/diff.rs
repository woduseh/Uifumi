use crate::{
    workspace::{load_workspace, materialize_workspace_files, scan_assets, unpack_to_dir, ArtifactKind},
    Result, UifumiError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DiffStatus {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffFileEntry {
    pub path: String,
    pub status: DiffStatus,
    pub kind: String,
    pub size_delta: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unified_diff: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

struct TempStage(Option<PathBuf>);
impl Drop for TempStage {
    fn drop(&mut self) {
        if let Some(ref p) = self.0 {
            let _ = fs::remove_dir_all(p);
        }
    }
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
    let (workspace_dir, _stage) = if target.is_dir() {
        (target.to_path_buf(), TempStage(None))
    } else {
        let tmp = std::env::temp_dir().join(format!("uifumi_diff_{}", Uuid::new_v4()));
        unpack_to_dir(target, &tmp)?;
        (tmp.clone(), TempStage(Some(tmp)))
    };

    let doc = load_workspace(&workspace_dir)?;
    let text_files = materialize_workspace_files(&doc)?;
    let assets = scan_assets(&workspace_dir)?;
    let mut asset_hashes = BTreeMap::new();
    for a in assets {
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Ok(bytes) = fs::read(&full) {
            let mut hasher = Sha256::new();
            hasher.update(&bytes);
            let hex = format!("{:x}", hasher.finalize());
            asset_hashes.insert(a.path, (hex, bytes.len() as u64));
        }
    }
    Ok(NormalizedTarget {
        kind: doc.kind,
        text_files,
        asset_hashes,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditOp {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

fn compute_unified_diff(left_text: &str, right_text: &str, max_lines: usize) -> String {
    let a: Vec<&str> = left_text.lines().collect();
    let b: Vec<&str> = right_text.lines().collect();

    // Trim common prefix & suffix to keep LCS table tiny
    let mut prefix = 0usize;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (a.len() - prefix)
        && suffix < (b.len() - prefix)
        && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];

    let mut ops: Vec<EditOp> = Vec::new();
    for idx in 0..prefix {
        ops.push(EditOp::Equal(idx, idx));
    }

    if a_mid.len() * b_mid.len() <= 250_000 {
        let n = a_mid.len();
        let m = b_mid.len();
        let mut dp = vec![vec![0u32; m + 1]; n + 1];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i][j] = if a_mid[i] == b_mid[j] {
                    dp[i + 1][j + 1] + 1
                } else {
                    dp[i + 1][j].max(dp[i][j + 1])
                };
            }
        }
        let mut i = 0;
        let mut j = 0;
        while i < n && j < m {
            if a_mid[i] == b_mid[j] {
                ops.push(EditOp::Equal(prefix + i, prefix + j));
                i += 1;
                j += 1;
            } else if dp[i + 1][j] >= dp[i][j + 1] {
                ops.push(EditOp::Delete(prefix + i));
                i += 1;
            } else {
                ops.push(EditOp::Insert(prefix + j));
                j += 1;
            }
        }
        while i < n {
            ops.push(EditOp::Delete(prefix + i));
            i += 1;
        }
        while j < m {
            ops.push(EditOp::Insert(prefix + j));
            j += 1;
        }
    } else {
        for i in 0..a_mid.len() {
            ops.push(EditOp::Delete(prefix + i));
        }
        for j in 0..b_mid.len() {
            ops.push(EditOp::Insert(prefix + j));
        }
    }

    for k in 0..suffix {
        ops.push(EditOp::Equal(a.len() - suffix + k, b.len() - suffix + k));
    }

    let context = 3usize;
    let changed_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| (!matches!(op, EditOp::Equal(_, _))).then_some(idx))
        .collect();
    if changed_indices.is_empty() {
        return String::new();
    }

    // Group into hunks with context
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for idx in changed_indices {
        let start = idx.saturating_sub(context);
        let end = (idx + context + 1).min(ops.len());
        if let Some(last) = hunks.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        hunks.push((start, end));
    }

    let mut lines: Vec<String> = Vec::new();
    for (h_start, h_end) in hunks {
        let slice = &ops[h_start..h_end];
        let mut a_start = 1usize;
        let mut b_start = 1usize;
        for op in slice {
            match *op {
                EditOp::Equal(ai, bi) => {
                    a_start = ai + 1;
                    b_start = bi + 1;
                    break;
                }
                EditOp::Delete(ai) => {
                    a_start = ai + 1;
                    break;
                }
                EditOp::Insert(bi) => {
                    b_start = bi + 1;
                    break;
                }
            }
        }
        let a_count = slice
            .iter()
            .filter(|op| matches!(op, EditOp::Equal(_, _) | EditOp::Delete(_)))
            .count();
        let b_count = slice
            .iter()
            .filter(|op| matches!(op, EditOp::Equal(_, _) | EditOp::Insert(_)))
            .count();
        lines.push(format!("@@ -{a_start},{a_count} +{b_start},{b_count} @@"));
        for op in slice {
            if lines.len() >= max_lines {
                lines.push("... (diff가 길어 이하 생략되었습니다)".into());
                return lines.join("\n");
            }
            match *op {
                EditOp::Equal(ai, _) => lines.push(format!(" {}", a[ai])),
                EditOp::Delete(ai) => lines.push(format!("-{}", a[ai])),
                EditOp::Insert(bi) => lines.push(format!("+{}", b[bi])),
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

    #[test]
    fn diffs_two_charx_archives_detecting_lore_edit_and_added_asset() {
        let root = std::env::temp_dir().join(format!("uifumi_diff_test_{}", Uuid::new_v4()));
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

        // Modify lorebook and add an image asset
        doc.lorebook[0].content = "Line A\nLine B updated\n".into();
        save_workspace(&ws, &doc).unwrap();
        fs::create_dir_all(ws.join("assets").join("other")).unwrap();
        fs::write(ws.join("assets").join("other").join("smile.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();
        pack_from_dir(&ws, &v2).unwrap();

        let report = diff_targets(&v1, &v2).unwrap();
        let lore_diff = report
            .files
            .iter()
            .find(|f| f.path.to_ascii_lowercase().starts_with("lorebook/001_world"))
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

        let _ = fs::remove_dir_all(&root);
    }
}
