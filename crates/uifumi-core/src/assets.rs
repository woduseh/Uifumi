use crate::{
    codec_charx::{detect_magic_ext, sanitize_rel_path},
    refactor::{rewrite_asset_refs_in_workspace, AssetRefReplacement, AssetRenameReport},
    workspace::{
        load_workspace, read_raw_sidecar, sanitize_slug, save_workspace, scan_assets, write_atomic,
        write_raw_sidecar, AssetEntry, LorebookItem, RisumAssetRecord,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
};
use uuid::Uuid;

pub const ASSET_OUTPUT_START: &str = "<!-- uifumi:asset-output:start -->";
pub const ASSET_OUTPUT_END: &str = "<!-- uifumi:asset-output:end -->";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WebpOptimizeReport {
    pub scanned: usize,
    pub converted: usize,
    #[cfg_attr(test, ts(type = "number"))]
    pub saved_bytes: u64,
    pub details: Vec<String>,
    #[serde(default)]
    pub updated_files: Vec<String>,
    #[serde(default)]
    pub renamed_paths: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AssetDimension {
    pub index: usize,
    pub suggested_label: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AssetWizardAnalysis {
    pub delimiter: String,
    pub segment_count: usize,
    pub matched_files: Vec<String>,
    pub excluded_files: Vec<String>,
    pub dimensions: Vec<AssetDimension>,
    pub generated_block: String,
}

pub fn list_workspace_assets(workspace_dir: &Path) -> Result<Vec<AssetEntry>> {
    scan_assets(workspace_dir)
}

pub fn optimize_assets_webp(workspace_dir: &Path) -> Result<WebpOptimizeReport> {
    let assets = scan_assets(workspace_dir)?;
    let mut raw = read_raw_sidecar(workspace_dir);
    let mut converted = 0usize;
    let mut saved_bytes = 0u64;
    let mut details = Vec::new();
    let mut renamed_paths = Vec::new();
    let mut path_renames: HashMap<String, String> = HashMap::new();

    let mut ref_replacements: Vec<AssetRefReplacement> = Vec::new();

    let candidates: Vec<&AssetEntry> = assets
        .iter()
        .filter(|asset| {
            // image 0.25 uses pure-Rust image-webp (lossless-only), so only convert lossless inputs.
            if asset.is_icon || !matches!(asset.ext.as_str(), "png" | "bmp") {
                return false;
            }
            let full_path =
                workspace_dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            !full_path.with_extension("webp").exists()
        })
        .collect();

    let encoded_results: Vec<Option<(Vec<u8>, u64)>> =
        crate::diagnose::parallel_map(&candidates, |asset| {
            let full_path =
                workspace_dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            let orig_bytes = fs::read(&full_path).ok()?;
            let img = image::load_from_memory(&orig_bytes).ok()?;
            let mut webp_buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut webp_buf, image::ImageFormat::WebP).ok()?;
            let new_bytes = webp_buf.into_inner();
            if new_bytes.len() < orig_bytes.len() {
                let diff = (orig_bytes.len() - new_bytes.len()) as u64;
                Some((new_bytes, diff))
            } else {
                None
            }
        });

    for (asset, encoded) in candidates.into_iter().zip(encoded_results) {
        let Some((new_bytes, diff)) = encoded else {
            continue;
        };
        let full_path = workspace_dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let new_path = full_path.with_extension("webp");
        if new_path.exists() {
            continue;
        }
        write_atomic(&new_path, &new_bytes)?;
        let _ = fs::remove_file(&full_path);
        let new_rel = asset
            .path
            .rsplit_once('.')
            .map(|(stem, _)| format!("{stem}.webp"))
            .unwrap_or_else(|| format!("{}.webp", asset.path));
        saved_bytes += diff;
        converted += 1;
        details.push(format!("{} -> {} (-{} bytes)", asset.path, new_rel, diff));
        renamed_paths.push((asset.path.clone(), new_rel.clone()));
        ref_replacements.push(AssetRefReplacement {
            old_stem: asset.name.clone(),
            new_stem: asset.name.clone(),
            old_filename: format!("{}.{}", asset.name, asset.ext),
            new_filename: format!("{}.webp", asset.name),
            old_rel: asset.path.clone(),
            new_rel: new_rel.clone(),
        });
        path_renames.insert(asset.path.clone(), new_rel);
    }

    if !path_renames.is_empty() {
        for rec in &mut raw.risum_asset_map {
            if let Some(next_path) = path_renames.get(&rec.file_path) {
                rec.file_path = next_path.clone();
                rec.ext = "webp".into();
            }
        }
        write_raw_sidecar(workspace_dir, &raw)?;
    }

    let (updated_files, _) = if !ref_replacements.is_empty() {
        rewrite_asset_refs_in_workspace(workspace_dir, &ref_replacements)?
    } else {
        (Vec::new(), 0)
    };

    Ok(WebpOptimizeReport {
        scanned: assets.len(),
        converted,
        saved_bytes,
        details,
        updated_files,
        renamed_paths,
    })
}

pub fn analyze_asset_wizard(workspace_dir: &Path) -> Result<AssetWizardAnalysis> {
    let assets = scan_assets(workspace_dir)?;
    let candidates: Vec<&AssetEntry> = assets
        .iter()
        .filter(|a| {
            !a.is_icon
                && !a.path.starts_with("assets/background/")
                && matches!(
                    a.ext.as_str(),
                    "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp"
                )
        })
        .collect();

    if candidates.is_empty() {
        return Ok(AssetWizardAnalysis {
            delimiter: String::new(),
            segment_count: 0,
            matched_files: Vec::new(),
            excluded_files: Vec::new(),
            dimensions: Vec::new(),
            generated_block: String::new(),
        });
    }

    let delimiters = ['_', '-', '.', ' '];
    let mut best_delim = None;
    let mut best_count = 1usize;
    let mut best_size = 0usize;

    for d in delimiters {
        let mut groups: BTreeMap<usize, usize> = BTreeMap::new();
        for c in &candidates {
            let count = c.name.split(d).count();
            if count >= 2 {
                *groups.entry(count).or_insert(0) += 1;
            }
        }
        for (count, size) in groups {
            if size > best_size || (size == best_size && count > best_count) {
                best_delim = Some(d);
                best_count = count;
                best_size = size;
            }
        }
    }

    let mut matched = Vec::new();
    let mut excluded = Vec::new();
    let mut dim_sets: Vec<BTreeSet<String>> = vec![BTreeSet::new(); best_count];

    for c in &candidates {
        let parts: Vec<&str> = match best_delim {
            Some(d) => c.name.split(d).collect(),
            None => vec![c.name.as_str()],
        };
        if parts.len() == best_count {
            matched.push(c.name.clone());
            for (i, p) in parts.iter().enumerate() {
                if !p.is_empty() {
                    dim_sets[i].insert((*p).to_string());
                }
            }
        } else {
            excluded.push(c.path.clone());
        }
    }

    let labels = ["character", "outfit", "emotion"];
    let dimensions: Vec<AssetDimension> = dim_sets
        .into_iter()
        .enumerate()
        .map(|(i, set)| AssetDimension {
            index: i,
            suggested_label: labels
                .get(i)
                .map(|s| (*s).to_string())
                .unwrap_or_else(|| format!("dim_{}", i + 1)),
            values: set.into_iter().collect(),
        })
        .collect();

    let delim_str = best_delim.map(|c| c.to_string()).unwrap_or_default();
    let pattern = dimensions
        .iter()
        .map(|d| format!("{{{}}}", d.suggested_label))
        .collect::<Vec<_>>()
        .join(&delim_str);
    let mut lines = vec![
        ASSET_OUTPUT_START.to_string(),
        "[Image Output Rules]".to_string(),
        format!("- Use `<img src=\"{pattern}\">` using only valid filenames below."),
    ];
    for d in &dimensions {
        lines.push(format!("- {}: {}", d.suggested_label, d.values.join(", ")));
    }
    lines.push(format!("- Available ({}): {}", matched.len(), matched.join(", ")));
    lines.push(ASSET_OUTPUT_END.to_string());

    Ok(AssetWizardAnalysis {
        delimiter: delim_str,
        segment_count: best_count,
        matched_files: matched,
        excluded_files: excluded,
        dimensions,
        generated_block: lines.join("\n"),
    })
}

fn upsert_wizard_block(existing: &str, block: &str) -> String {
    if let Some(start) = existing.find(ASSET_OUTPUT_START) {
        let search_from = start + ASSET_OUTPUT_START.len();
        if let Some(rel_end) = existing[search_from..].find(ASSET_OUTPUT_END) {
            let end = search_from + rel_end;
            let before = existing[..start].trim_end();
            let after = existing[end + ASSET_OUTPUT_END.len()..].trim_start();
            let mut out = String::new();
            if !before.is_empty() {
                out.push_str(before);
                out.push_str("\n\n");
            }
            out.push_str(block);
            if !after.is_empty() {
                out.push_str("\n\n");
                out.push_str(after);
            }
            return out;
        }
    }
    if existing.trim().is_empty() {
        block.to_string()
    } else {
        format!("{}\n\n{}", existing.trim_end(), block)
    }
}

pub fn apply_asset_wizard(
    workspace_dir: &Path,
    target: &str,
    custom_block: Option<&str>,
) -> Result<String> {
    let mut doc = load_workspace(workspace_dir)?;
    let block = match custom_block {
        Some(b) if !b.trim().is_empty() => b.to_string(),
        _ => analyze_asset_wizard(workspace_dir)?.generated_block,
    };
    if block.trim().is_empty() {
        return Err(UifumiError::Format(
            "assets/ 아래에 분석할 이미지 에셋이 없습니다.".into(),
        ));
    }

    match target {
        "global_note" => {
            doc.global_note = upsert_wizard_block(&doc.global_note, &block);
        }
        "lorebook" => {
            if let Some(entry) = doc
                .lorebook
                .iter_mut()
                .find(|l| l.comment == "에셋 출력 규칙" || l.content.contains(ASSET_OUTPUT_START))
            {
                entry.content = upsert_wizard_block(&entry.content, &block);
            } else {
                doc.lorebook.push(LorebookItem {
                    id: "asset_output_rules".into(),
                    comment: "에셋 출력 규칙".into(),
                    always_active: true,
                    insert_order: 90,
                    mode: "normal".into(),
                    position: "before_char".into(),
                    probability: 100,
                    content: block.clone(),
                    ..Default::default()
                });
            }
        }
        _ => {
            return Err(UifumiError::Format(format!(
                "지원하지 않는 삽입 대상입니다: {target} (global_note 또는 lorebook)"
            )))
        }
    }

    save_workspace(workspace_dir, &doc)?;
    Ok(block)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AssetImportReport {
    pub imported: Vec<String>,
    pub converted_webp: usize,
    #[cfg_attr(test, ts(type = "number"))]
    pub saved_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UploadedAssetBytes {
    pub filename: String,
    pub data_base64: String,
}

fn safe_asset_subdir(subdir: &str) -> &str {
    match subdir.trim() {
        "icon" => "icon",
        "background" => "background",
        _ => "other",
    }
}

fn maybe_convert_to_webp(bytes: &[u8], ext: &str, convert_webp: bool) -> (Vec<u8>, String, u64) {
    if !convert_webp || !matches!(ext, "png" | "bmp") {
        return (bytes.to_vec(), ext.to_string(), 0);
    }
    if let Ok(img) = image::load_from_memory(bytes) {
        let mut buf = std::io::Cursor::new(Vec::new());
        if img.write_to(&mut buf, image::ImageFormat::WebP).is_ok() {
            let webp_bytes = buf.into_inner();
            if webp_bytes.len() < bytes.len() {
                let saved = (bytes.len() - webp_bytes.len()) as u64;
                return (webp_bytes, "webp".into(), saved);
            }
        }
    }
    (bytes.to_vec(), ext.to_string(), 0)
}

fn write_imported_asset(
    workspace_dir: &Path,
    subdir: &str,
    orig_filename: &str,
    raw_bytes: &[u8],
    convert_webp: bool,
    raw_sidecar: &mut crate::workspace::RawSidecar,
) -> Result<(String, bool, u64)> {
    let p = Path::new(orig_filename);
    let orig_stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset");
    let orig_ext = p
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| detect_magic_ext(raw_bytes).to_string());

    let (final_bytes, final_ext, saved) = maybe_convert_to_webp(raw_bytes, &orig_ext, convert_webp);
    let clean_stem = sanitize_slug(orig_stem, "asset");
    let sub = safe_asset_subdir(subdir);
    let target_dir = workspace_dir.join("assets").join(sub);
    fs::create_dir_all(&target_dir)?;

    let mut candidate_stem = clean_stem.clone();
    let mut counter = 2usize;
    let mut dest = target_dir.join(format!("{candidate_stem}.{final_ext}"));
    while dest.exists() {
        candidate_stem = format!("{clean_stem}_{counter}");
        dest = target_dir.join(format!("{candidate_stem}.{final_ext}"));
        counter += 1;
    }

    write_atomic(&dest, &final_bytes)?;
    let rel_path = format!("assets/{sub}/{candidate_stem}.{final_ext}");

    if matches!(
        raw_sidecar.kind,
        Some(crate::workspace::ArtifactKind::Risum)
    ) {
        raw_sidecar.risum_asset_map.push(RisumAssetRecord {
            name: candidate_stem,
            ext: final_ext.clone(),
            file_path: rel_path.clone(),
            uri: String::new(),
        });
    }

    Ok((rel_path, final_ext == "webp" && orig_ext != "webp", saved))
}

struct PreparedImportAsset {
    orig_stem: String,
    final_bytes: Vec<u8>,
    final_ext: String,
    did_webp: bool,
    saved: u64,
}

pub fn import_asset_files(
    workspace_dir: &Path,
    source_paths: &[String],
    subdir: &str,
    convert_webp: bool,
) -> Result<AssetImportReport> {
    let mut raw = read_raw_sidecar(workspace_dir);
    let mut imported = Vec::new();
    let mut converted_webp = 0usize;
    let mut saved_bytes = 0u64;

    let valid_paths: Vec<&Path> = source_paths
        .iter()
        .map(Path::new)
        .filter(|p| p.is_file())
        .collect();

    let prepared: Vec<Result<PreparedImportAsset>> =
        crate::diagnose::parallel_map(&valid_paths, |p| {
            let fname = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("asset.png");
            let bytes = fs::read(p)?;
            let orig_stem = Path::new(fname)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("asset")
                .to_string();
            let orig_ext = Path::new(fname)
                .extension()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| detect_magic_ext(&bytes).to_string());
            let (final_bytes, final_ext, saved) =
                maybe_convert_to_webp(&bytes, &orig_ext, convert_webp);
            let did_webp = final_ext == "webp" && orig_ext != "webp";
            Ok(PreparedImportAsset {
                orig_stem,
                final_bytes,
                final_ext,
                did_webp,
                saved,
            })
        });

    let sub = safe_asset_subdir(subdir);
    let target_dir = workspace_dir.join("assets").join(sub);
    if !prepared.is_empty() {
        fs::create_dir_all(&target_dir)?;
    }

    for item_res in prepared {
        let item = item_res?;
        let clean_stem = sanitize_slug(&item.orig_stem, "asset");
        let mut candidate_stem = clean_stem.clone();
        let mut counter = 2usize;
        let mut dest = target_dir.join(format!("{candidate_stem}.{}", item.final_ext));
        while dest.exists() {
            candidate_stem = format!("{clean_stem}_{counter}");
            dest = target_dir.join(format!("{candidate_stem}.{}", item.final_ext));
            counter += 1;
        }
        write_atomic(&dest, &item.final_bytes)?;
        let rel = format!("assets/{sub}/{candidate_stem}.{}", item.final_ext);
        if matches!(raw.kind, Some(crate::workspace::ArtifactKind::Risum)) {
            raw.risum_asset_map.push(RisumAssetRecord {
                name: candidate_stem,
                ext: item.final_ext,
                file_path: rel.clone(),
                uri: String::new(),
            });
        }
        imported.push(rel);
        if item.did_webp {
            converted_webp += 1;
        }
        saved_bytes += item.saved;
    }

    if !imported.is_empty() && matches!(raw.kind, Some(crate::workspace::ArtifactKind::Risum)) {
        write_raw_sidecar(workspace_dir, &raw)?;
    }

    Ok(AssetImportReport {
        imported,
        converted_webp,
        saved_bytes,
    })
}

pub fn import_asset_bytes(
    workspace_dir: &Path,
    items: &[UploadedAssetBytes],
    subdir: &str,
    convert_webp: bool,
) -> Result<AssetImportReport> {
    let mut raw = read_raw_sidecar(workspace_dir);
    let mut imported = Vec::new();
    let mut converted_webp = 0usize;
    let mut saved_bytes = 0u64;

    for item in items {
        let bytes = B64
            .decode(item.data_base64.trim())
            .map_err(|e| UifumiError::Format(format!("에셋 Base64 디코딩 실패: {e}")))?;
        let (rel, did_webp, saved) = write_imported_asset(
            workspace_dir,
            subdir,
            &item.filename,
            &bytes,
            convert_webp,
            &mut raw,
        )?;
        imported.push(rel);
        if did_webp {
            converted_webp += 1;
        }
        saved_bytes += saved;
    }

    if !imported.is_empty() && matches!(raw.kind, Some(crate::workspace::ArtifactKind::Risum)) {
        write_raw_sidecar(workspace_dir, &raw)?;
    }

    Ok(AssetImportReport {
        imported,
        converted_webp,
        saved_bytes,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchAssetRenameReport {
    pub renamed: Vec<(String, String)>,
    pub updated_files: Vec<String>,
    pub occurrences: usize,
}

pub fn rename_workspace_assets_batch(
    workspace_dir: &Path,
    renames: &[(String, String)],
) -> Result<BatchAssetRenameReport> {
    let mut raw = read_raw_sidecar(workspace_dir);
    let mut raw_updated = false;
    let mut renamed = Vec::with_capacity(renames.len());
    let mut replacements = Vec::with_capacity(renames.len());

    for (rel_path, new_stem_raw) in renames {
        let norm_rel = sanitize_rel_path(rel_path)?;
        if !norm_rel.starts_with("assets/") {
            return Err(UifumiError::Format(format!(
                "잘못된 에셋 경로입니다: {rel_path}"
            )));
        }
        let stem_input = Path::new(new_stem_raw)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(new_stem_raw.as_str());
        let clean = sanitize_slug(stem_input, "");
        if clean.is_empty() {
            return Err(UifumiError::Format("새 에셋 이름이 비어 있습니다.".into()));
        }
        let old_full = workspace_dir.join(norm_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !old_full.is_file() {
            return Err(UifumiError::Format(format!(
                "에셋 파일을 찾을 수 없습니다: {norm_rel}"
            )));
        }
        let old_stem = old_full
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let ext = old_full
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let parent = old_full
            .parent()
            .ok_or_else(|| UifumiError::Format("상위 경로를 찾을 수 없습니다.".into()))?;
        let new_full = parent.join(format!("{clean}.{ext}"));
        if new_full != old_full {
            let case_only = old_full
                .to_string_lossy()
                .eq_ignore_ascii_case(&new_full.to_string_lossy());
            if case_only {
                let tmp = parent.join(format!(".uifumi_case_{}.{ext}", Uuid::new_v4()));
                fs::rename(&old_full, &tmp)?;
                if let Err(err) = fs::rename(&tmp, &new_full) {
                    let _ = fs::rename(&tmp, &old_full);
                    return Err(err.into());
                }
            } else {
                if new_full.exists() {
                    return Err(UifumiError::Format(format!(
                        "같은 이름의 에셋이 이미 존재합니다: {clean}.{ext}"
                    )));
                }
                fs::rename(&old_full, &new_full)?;
            }
        }

        let parent_rel = norm_rel
            .rsplit_once('/')
            .map(|(dir, _)| dir)
            .unwrap_or("assets/other");
        let new_rel = format!("{parent_rel}/{clean}.{ext}");

        for rec in &mut raw.risum_asset_map {
            if rec.file_path == norm_rel {
                rec.name = clean.clone();
                rec.file_path = new_rel.clone();
                raw_updated = true;
            }
        }

        if old_stem != clean || norm_rel != new_rel {
            replacements.push(AssetRefReplacement {
                old_stem: old_stem.clone(),
                new_stem: clean.clone(),
                old_filename: format!("{old_stem}.{ext}"),
                new_filename: format!("{clean}.{ext}"),
                old_rel: norm_rel.clone(),
                new_rel: new_rel.clone(),
            });
        }
        renamed.push((norm_rel, new_rel));
    }

    if raw_updated {
        write_raw_sidecar(workspace_dir, &raw)?;
    }

    let (updated_files, occurrences) = if !replacements.is_empty() {
        rewrite_asset_refs_in_workspace(workspace_dir, &replacements)?
    } else {
        (Vec::new(), 0)
    };

    Ok(BatchAssetRenameReport {
        renamed,
        updated_files,
        occurrences,
    })
}

pub fn rename_workspace_asset(
    workspace_dir: &Path,
    rel_path: &str,
    new_stem: &str,
) -> Result<AssetRenameReport> {
    let batch = rename_workspace_assets_batch(
        workspace_dir,
        &[(rel_path.to_string(), new_stem.to_string())],
    )?;
    let new_rel = batch
        .renamed
        .into_iter()
        .next()
        .map(|(_, next)| next)
        .unwrap_or_default();
    Ok(AssetRenameReport {
        path: new_rel,
        updated_files: batch.updated_files,
        occurrences: batch.occurrences,
    })
}

pub fn delete_workspace_assets_batch(
    workspace_dir: &Path,
    rel_paths: &[String],
) -> Result<Vec<String>> {
    let mut raw = read_raw_sidecar(workspace_dir);
    let prev_len = raw.risum_asset_map.len();
    let mut deleted = Vec::with_capacity(rel_paths.len());

    for rel_path in rel_paths {
        let norm_rel = sanitize_rel_path(rel_path)?;
        if !norm_rel.starts_with("assets/") {
            return Err(UifumiError::Format(format!(
                "잘못된 에셋 경로입니다: {rel_path}"
            )));
        }
        let full = workspace_dir.join(norm_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if full.is_file() {
            fs::remove_file(&full)?;
        }
        raw.risum_asset_map.retain(|r| r.file_path != norm_rel);
        deleted.push(norm_rel);
    }

    if raw.risum_asset_map.len() != prev_len {
        write_raw_sidecar(workspace_dir, &raw)?;
    }
    Ok(deleted)
}

pub fn delete_workspace_asset(workspace_dir: &Path, rel_path: &str) -> Result<()> {
    delete_workspace_assets_batch(workspace_dir, &[rel_path.to_string()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{init_workspace, ArtifactKind};

    #[test]
    fn asset_wizard_supports_risum_root_assets_and_guards_reversed_markers() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Risum, "ModAssets").unwrap();
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("assets").join("ui_casual_smile.png"), b"x").unwrap();
        fs::write(dir.join("assets").join("ui_formal_angry.png"), b"x").unwrap();

        let analysis = analyze_asset_wizard(dir).unwrap();
        assert_eq!(analysis.delimiter, "_");
        assert_eq!(analysis.segment_count, 3);
        assert_eq!(analysis.matched_files.len(), 2);
        assert_eq!(
            analysis
                .dimensions
                .iter()
                .map(|d| d.suggested_label.as_str())
                .collect::<Vec<_>>(),
            vec!["character", "outfit", "emotion"]
        );
        assert!(analysis
            .generated_block
            .contains("<img src=\"{character}_{outfit}_{emotion}\">"));

        let reversed = format!("prefix {ASSET_OUTPUT_END} middle {ASSET_OUTPUT_START} tail");
        let updated = upsert_wizard_block(&reversed, &analysis.generated_block);
        assert!(updated.starts_with(&reversed));
        assert!(updated.ends_with(ASSET_OUTPUT_END));
    }

    #[test]
    fn rename_allows_case_only_change_and_webp_optimizer_skips_existing_webp() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "AssetBot").unwrap();
        let other = dir.join("assets").join("other");
        fs::create_dir_all(&other).unwrap();

        let img = image::RgbaImage::from_fn(32, 32, |_, _| image::Rgba([20, 40, 60, 255]));
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
        fs::write(other.join("Hero.png"), png_bytes.get_ref()).unwrap();
        fs::write(other.join("existing.png"), png_bytes.get_ref()).unwrap();
        fs::write(other.join("existing.webp"), b"KEEP-EXISTING-WEBP").unwrap();

        let renamed = rename_workspace_asset(dir, "assets/other/Hero.png", "hero").unwrap();
        assert_eq!(renamed.path, "assets/other/hero.png");
        let names: Vec<String> = fs::read_dir(&other)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        assert!(names.contains(&"hero.png".to_string()));

        let opt = optimize_assets_webp(dir).unwrap();
        assert_eq!(
            fs::read(other.join("existing.webp")).unwrap(),
            b"KEEP-EXISTING-WEBP"
        );
        assert!(other.join("existing.png").exists());
        assert_eq!(opt.converted, opt.renamed_paths.len());
    }
}
