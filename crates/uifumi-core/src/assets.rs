use crate::{
    codec_charx::{detect_magic_ext, sanitize_ext, sanitize_rel_path},
    refactor::{rewrite_asset_refs_in_workspace, AssetRefReplacement, AssetRenameReport},
    workspace::{
        load_workspace, read_raw_sidecar, sanitize_slug, save_workspace, scan_assets, write_atomic,
        write_raw_sidecar, ArtifactKind, AssetEntry, LorebookItem, RegexItem, RisumAssetRecord,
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
pub const DEFAULT_WEBP_LOSSY_QUALITY: f32 = 85.0;
const THUMB_MAX_DIM: u32 = 256;
const THUMB_WEBP_QUALITY: f32 = 78.0;

fn encode_webp_image(img: &image::DynamicImage, lossless: bool, quality: f32) -> Option<Vec<u8>> {
    if img.width() == 0 || img.height() == 0 {
        return None;
    }
    if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        let encoder = webp::Encoder::from_rgba(rgba.as_raw(), rgba.width(), rgba.height());
        let mem = if lossless {
            encoder.encode_lossless()
        } else {
            encoder.encode(quality)
        };
        Some(mem.to_vec())
    } else {
        let rgb = img.to_rgb8();
        let encoder = webp::Encoder::from_rgb(rgb.as_raw(), rgb.width(), rgb.height());
        let mem = if lossless {
            encoder.encode_lossless()
        } else {
            encoder.encode(quality)
        };
        Some(mem.to_vec())
    }
}

fn is_webp_candidate_ext(ext: &str, lossless: bool) -> bool {
    if lossless {
        matches!(ext, "png" | "bmp")
    } else {
        matches!(ext, "png" | "bmp" | "jpg" | "jpeg")
    }
}

pub fn mime_for_ext(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".avif") {
        "image/avif"
    } else if lower.ends_with(".bmp") {
        "image/bmp"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else if lower.ends_with(".ogg") {
        "audio/ogg"
    } else if lower.ends_with(".wav") {
        "audio/wav"
    } else if lower.ends_with(".mp4") {
        "video/mp4"
    } else if lower.ends_with(".webm") {
        "video/webm"
    } else {
        "application/octet-stream"
    }
}

/// 256px WebP 썸네일을 `.uifumi/thumbs/`에 캐싱해 반환합니다.
/// 애니메이션 GIF·SVG·오디오·비디오 또는 디코딩 불가 파일은 원본 바이트와 MIME을 반환합니다.
pub fn get_or_create_thumbnail(
    workspace_dir: &Path,
    rel_path: &str,
) -> Result<(Vec<u8>, &'static str)> {
    let norm_rel = sanitize_rel_path(rel_path)?;
    if !norm_rel.starts_with("assets/") {
        return Err(UifumiError::Format(format!(
            "잘못된 에셋 경로입니다: {rel_path}"
        )));
    }
    let full_path = workspace_dir.join(norm_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    let meta = fs::metadata(&full_path)?;
    if !meta.is_file() {
        return Err(UifumiError::Format(format!(
            "에셋 파일을 찾을 수 없습니다: {norm_rel}"
        )));
    }

    let ext = full_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_raster = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "avif");
    if !is_raster {
        return Ok((fs::read(&full_path)?, mime_for_ext(&norm_rel)));
    }

    let (sec, nsec) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    let key_src = format!("{norm_rel}|{}|{sec}|{nsec}", meta.len());
    let key_hash = crate::sha256_hex(key_src.as_bytes());
    let cache_dir = workspace_dir.join(".uifumi").join("thumbs");
    let cache_path = cache_dir.join(format!("{}.webp", &key_hash[..24]));

    if let Ok(cached) = fs::read(&cache_path) {
        if !cached.is_empty() {
            return Ok((cached, "image/webp"));
        }
    }

    let orig_bytes = fs::read(&full_path)?;
    let Ok(img) = image::load_from_memory(&orig_bytes) else {
        return Ok((orig_bytes, mime_for_ext(&norm_rel)));
    };
    let thumb_img = if img.width() > THUMB_MAX_DIM || img.height() > THUMB_MAX_DIM {
        img.resize(
            THUMB_MAX_DIM,
            THUMB_MAX_DIM,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let Some(webp_bytes) = encode_webp_image(&thumb_img, false, THUMB_WEBP_QUALITY) else {
        return Ok((orig_bytes, mime_for_ext(&norm_rel)));
    };
    let _ = write_atomic(&cache_path, &webp_bytes);
    Ok((webp_bytes, "image/webp"))
}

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
    optimize_assets_webp_with_options(workspace_dir, false)
}

fn optimize_assets_webp_disk_only(
    workspace_dir: &Path,
    lossless: bool,
) -> Result<(WebpOptimizeReport, Vec<AssetRefReplacement>)> {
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
            if asset.is_icon || !is_webp_candidate_ext(&asset.ext, lossless) {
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
            let new_bytes = encode_webp_image(&img, lossless, DEFAULT_WEBP_LOSSY_QUALITY)?;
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
        if let Err(err) = fs::remove_file(&full_path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                let _ = fs::remove_file(&new_path);
                return Err(err.into());
            }
        }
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

    Ok((
        WebpOptimizeReport {
            scanned: assets.len(),
            converted,
            saved_bytes,
            details,
            updated_files: Vec::new(),
            renamed_paths,
        },
        ref_replacements,
    ))
}

pub fn optimize_assets_webp_in_doc(
    workspace_dir: &Path,
    doc: &mut crate::workspace::WorkspaceDocument,
    lossless: bool,
) -> Result<WebpOptimizeReport> {
    let (mut report, ref_replacements) = optimize_assets_webp_disk_only(workspace_dir, lossless)?;
    if !ref_replacements.is_empty() {
        let (updated_files, _) = crate::refactor::rewrite_asset_refs_in_doc(doc, &ref_replacements);
        report.updated_files = updated_files;
    }
    doc.assets = scan_assets(workspace_dir)?;
    Ok(report)
}

pub fn optimize_assets_webp_with_options(
    workspace_dir: &Path,
    lossless: bool,
) -> Result<WebpOptimizeReport> {
    let (mut report, ref_replacements) = optimize_assets_webp_disk_only(workspace_dir, lossless)?;
    if !ref_replacements.is_empty() {
        let (updated_files, _) = rewrite_asset_refs_in_workspace(workspace_dir, &ref_replacements)?;
        report.updated_files = updated_files;
    }
    Ok(report)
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

fn ensure_wizard_markers(raw: &str) -> String {
    let trimmed = raw.trim();
    let has_start = trimmed.contains(ASSET_OUTPUT_START);
    let has_end = trimmed.contains(ASSET_OUTPUT_END);
    match (has_start, has_end) {
        (true, true) => {
            let s = trimmed.find(ASSET_OUTPUT_START).unwrap_or(0);
            let after = s + ASSET_OUTPUT_START.len();
            if trimmed[after..].contains(ASSET_OUTPUT_END) {
                trimmed.to_string()
            } else {
                format!("{ASSET_OUTPUT_START}\n{trimmed}\n{ASSET_OUTPUT_END}")
            }
        }
        (true, false) => format!("{trimmed}\n{ASSET_OUTPUT_END}"),
        (false, true) => format!("{ASSET_OUTPUT_START}\n{trimmed}"),
        (false, false) => format!("{ASSET_OUTPUT_START}\n{trimmed}\n{ASSET_OUTPUT_END}"),
    }
}

pub fn apply_asset_wizard_in_doc(
    workspace_dir: &Path,
    doc: &mut crate::workspace::WorkspaceDocument,
    target: &str,
    custom_block: Option<&str>,
) -> Result<String> {
    let block = match custom_block {
        Some(b) if !b.trim().is_empty() => ensure_wizard_markers(b),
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
            if let Some(entry) = doc.lorebook.iter_mut().find(|l| {
                l.content.contains(ASSET_OUTPUT_START)
                    || l.comment == "에셋 출력 규칙"
                    || l.comment.contains("이미지 출력 규칙")
                    || l.comment.contains("Image Output Rules")
            }) {
                entry.content = upsert_wizard_block(&entry.content, &block);
            } else {
                doc.lorebook.push(LorebookItem {
                    id: "asset_output_rules".into(),
                    comment: "🖼️ 이미지 출력 규칙 (Image Output Rules)".into(),
                    keys: "image, asset, illustration, 이미지, 에셋, 출력 규칙".into(),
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

    if matches!(doc.kind, ArtifactKind::Charx | ArtifactKind::Risum)
        && !doc.regex_scripts.iter().any(|r| {
            r.regex_type.eq_ignore_ascii_case("editdisplay")
                && r.in_pattern.to_ascii_lowercase().contains("img")
                && r.in_pattern.to_ascii_lowercase().contains("src")
        })
    {
        doc.regex_scripts.push(RegexItem {
            id: "rx_asset_display".into(),
            comment: "🖼️ 인라인 에셋 표시 (Inline Asset Display)".into(),
            regex_type: "editdisplay".into(),
            flag: "gi".into(),
            able_flag: true,
            in_pattern: "<img\\s+src=[\"']?((?!https?:|data:|blob:|/)[^\"'>\\s]+)[\"']?\\s*/?>"
                .into(),
            out_pattern: "{{image::$1}}".into(),
            ..Default::default()
        });
    }

    Ok(block)
}

pub fn apply_asset_wizard(
    workspace_dir: &Path,
    target: &str,
    custom_block: Option<&str>,
) -> Result<String> {
    let mut doc = load_workspace(workspace_dir)?;
    let block = apply_asset_wizard_in_doc(workspace_dir, &mut doc, target, custom_block)?;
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

pub fn validate_asset_subdir(subdir: &str) -> Result<&'static str> {
    match subdir.trim() {
        "" | "other" => Ok("other"),
        "icon" => Ok("icon"),
        "background" => Ok("background"),
        other => Err(UifumiError::Format(format!(
            "지원하지 않는 에셋 하위 폴더입니다: '{other}' (허용: icon, background, other)"
        ))),
    }
}

pub fn preview_optimize_assets_webp(workspace_dir: &Path, lossless: bool) -> Result<Vec<String>> {
    let assets = scan_assets(workspace_dir)?;
    let candidates = assets
        .into_iter()
        .filter(|asset| {
            if asset.is_icon || !is_webp_candidate_ext(&asset.ext, lossless) {
                return false;
            }
            let full_path =
                workspace_dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            !full_path.with_extension("webp").exists()
        })
        .map(|a| a.path)
        .collect();
    Ok(candidates)
}

fn maybe_convert_to_webp(
    bytes: &[u8],
    ext: &str,
    convert_webp: bool,
    lossless: bool,
) -> (Vec<u8>, String, u64) {
    if !convert_webp || !is_webp_candidate_ext(ext, lossless) {
        return (bytes.to_vec(), ext.to_string(), 0);
    }
    if let Ok(img) = image::load_from_memory(bytes) {
        if let Some(webp_bytes) = encode_webp_image(&img, lossless, DEFAULT_WEBP_LOSSY_QUALITY) {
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
    lossless: bool,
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
        .and_then(sanitize_ext)
        .unwrap_or_else(|| detect_magic_ext(raw_bytes).to_string());

    let (final_bytes, final_ext, saved) =
        maybe_convert_to_webp(raw_bytes, &orig_ext, convert_webp, lossless);
    let clean_stem = sanitize_slug(orig_stem, "asset");
    let sub = validate_asset_subdir(subdir)?;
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
    import_asset_files_with_options(workspace_dir, source_paths, subdir, convert_webp, false)
}

pub fn import_asset_files_with_options(
    workspace_dir: &Path,
    source_paths: &[String],
    subdir: &str,
    convert_webp: bool,
    lossless: bool,
) -> Result<AssetImportReport> {
    let mut raw = read_raw_sidecar(workspace_dir);
    let mut imported = Vec::new();
    let mut converted_webp = 0usize;
    let mut saved_bytes = 0u64;

    let sub = validate_asset_subdir(subdir)?;
    let mut missing = Vec::new();
    let mut valid_paths: Vec<&Path> = Vec::with_capacity(source_paths.len());
    for raw_p in source_paths {
        let p = Path::new(raw_p);
        if p.is_file() {
            valid_paths.push(p);
        } else {
            missing.push(raw_p.clone());
        }
    }
    if !missing.is_empty() {
        return Err(UifumiError::Format(format!(
            "입고할 원본 파일을 찾을 수 없습니다: {}",
            missing.join(", ")
        )));
    }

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
                .and_then(sanitize_ext)
                .unwrap_or_else(|| detect_magic_ext(&bytes).to_string());
            let (final_bytes, final_ext, saved) =
                maybe_convert_to_webp(&bytes, &orig_ext, convert_webp, lossless);
            let did_webp = final_ext == "webp" && orig_ext != "webp";
            Ok(PreparedImportAsset {
                orig_stem,
                final_bytes,
                final_ext,
                did_webp,
                saved,
            })
        });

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
    import_asset_bytes_with_options(workspace_dir, items, subdir, convert_webp, false)
}

pub fn import_asset_bytes_with_options(
    workspace_dir: &Path,
    items: &[UploadedAssetBytes],
    subdir: &str,
    convert_webp: bool,
    lossless: bool,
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
            lossless,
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

type DiskAssetRenames = (Vec<(String, String)>, Vec<AssetRefReplacement>);

fn rename_workspace_assets_disk_only(
    workspace_dir: &Path,
    renames: &[(String, String)],
) -> Result<DiskAssetRenames> {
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
    Ok((renamed, replacements))
}

pub fn rename_workspace_assets_batch_in_doc(
    workspace_dir: &Path,
    doc: &mut crate::workspace::WorkspaceDocument,
    renames: &[(String, String)],
) -> Result<BatchAssetRenameReport> {
    let (renamed, replacements) = rename_workspace_assets_disk_only(workspace_dir, renames)?;
    let (updated_files, occurrences) = if !replacements.is_empty() {
        crate::refactor::rewrite_asset_refs_in_doc(doc, &replacements)
    } else {
        (Vec::new(), 0)
    };
    doc.assets = scan_assets(workspace_dir)?;
    Ok(BatchAssetRenameReport {
        renamed,
        updated_files,
        occurrences,
    })
}

pub fn rename_workspace_asset_in_doc(
    workspace_dir: &Path,
    doc: &mut crate::workspace::WorkspaceDocument,
    rel_path: &str,
    new_stem: &str,
) -> Result<AssetRenameReport> {
    let batch = rename_workspace_assets_batch_in_doc(
        workspace_dir,
        doc,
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

pub fn rename_workspace_assets_batch(
    workspace_dir: &Path,
    renames: &[(String, String)],
) -> Result<BatchAssetRenameReport> {
    let (renamed, replacements) = rename_workspace_assets_disk_only(workspace_dir, renames)?;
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
    let mut normalized = Vec::with_capacity(rel_paths.len());
    let mut missing = Vec::new();
    for rel_path in rel_paths {
        let norm_rel = sanitize_rel_path(rel_path)?;
        if !norm_rel.starts_with("assets/") {
            return Err(UifumiError::Format(format!(
                "잘못된 에셋 경로입니다: {rel_path}"
            )));
        }
        let full = workspace_dir.join(norm_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !full.is_file() {
            missing.push(norm_rel);
        } else {
            normalized.push((norm_rel, full));
        }
    }
    if !missing.is_empty() {
        return Err(UifumiError::Format(format!(
            "삭제할 에셋 파일을 찾을 수 없습니다: {}",
            missing.join(", ")
        )));
    }

    let mut raw = read_raw_sidecar(workspace_dir);
    let prev_len = raw.risum_asset_map.len();
    let mut deleted = Vec::with_capacity(normalized.len());

    for (norm_rel, full) in normalized {
        fs::remove_file(&full)?;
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
    use crate::{
        diagnose::diagnose_workspace,
        simulate::{simulate_workspace, SimulateRequest},
        workspace::init_workspace,
    };

    #[test]
    fn apply_wizard_wires_handoff_lorebook_and_display_regex_idempotently_with_custom_block() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "WizardBot").unwrap();
        let other = dir.join("assets").join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("alice_casual_smile.webp"), b"x").unwrap();
        fs::write(other.join("alice_formal_angry.webp"), b"x").unwrap();

        let auto_block = apply_asset_wizard(dir, "lorebook", None).unwrap();
        assert!(auto_block.starts_with(ASSET_OUTPUT_START));
        assert!(auto_block.ends_with(ASSET_OUTPUT_END));

        let doc1 = load_workspace(dir).unwrap();
        assert_eq!(doc1.lorebook.len(), 1);
        assert_eq!(
            doc1.lorebook[0].comment,
            "🖼️ 이미지 출력 규칙 (Image Output Rules)"
        );
        assert_eq!(
            doc1.lorebook[0].keys,
            "image, asset, illustration, 이미지, 에셋, 출력 규칙"
        );
        assert!(doc1.lorebook[0].always_active);
        assert_eq!(doc1.regex_scripts.len(), 1);
        assert_eq!(doc1.regex_scripts[0].id, "rx_asset_display");
        assert_eq!(
            doc1.regex_scripts[0].comment,
            "🖼️ 인라인 에셋 표시 (Inline Asset Display)"
        );
        assert_eq!(doc1.regex_scripts[0].regex_type, "editdisplay");
        assert_eq!(doc1.regex_scripts[0].flag, "gi");
        assert!(doc1.regex_scripts[0].able_flag);
        assert_eq!(doc1.regex_scripts[0].out_pattern, "{{image::$1}}");

        let custom_v1 = apply_asset_wizard(
            dir,
            "lorebook",
            Some("[Image Output Rules]\n- Custom v1: `<img src=\"alice_casual_smile\">`"),
        )
        .unwrap();
        assert!(custom_v1.starts_with(ASSET_OUTPUT_START));
        assert!(custom_v1.ends_with(ASSET_OUTPUT_END));

        let custom_v2 = apply_asset_wizard(
            dir,
            "lorebook",
            Some("[Image Output Rules]\n- Custom v2: `<img src=\"alice_formal_angry\">`"),
        )
        .unwrap();
        let doc2 = load_workspace(dir).unwrap();
        assert_eq!(doc2.lorebook.len(), 1);
        assert_eq!(doc2.regex_scripts.len(), 1);
        assert_eq!(doc2.lorebook[0].content, custom_v2);
        assert!(!doc2.lorebook[0].content.contains("Custom v1"));

        let diag = diagnose_workspace(dir).unwrap();
        assert_eq!(diag.error_count, 0);

        let sim = simulate_workspace(
            dir,
            &SimulateRequest {
                mode: "editdisplay".into(),
                input_text: Some(
                    "Local <img src=\"alice_casual_smile\"> vs remote <img src=\"https://example.com/a.png\">"
                        .into(),
                ),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            sim.after_regex,
            "Local {{image::alice_casual_smile}} vs remote <img src=\"https://example.com/a.png\">"
        );
    }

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

    #[test]
    fn webp_lossy_and_lossless_modes_plus_thumbnail_cache() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "WebpBot").unwrap();
        let other = dir.join("assets").join("other");
        fs::create_dir_all(&other).unwrap();

        let img = image::RgbImage::from_fn(384, 384, |x, y| {
            let r = ((x * 3 + y) % 255) as u8;
            let g = ((x + y * 5) % 255) as u8;
            let b = (((x ^ y) * 7) % 255) as u8;
            image::Rgb([r, g, b])
        });
        let dyn_img = image::DynamicImage::ImageRgb8(img);
        let mut png_buf = std::io::Cursor::new(Vec::new());
        dyn_img.write_to(&mut png_buf, image::ImageFormat::Png).unwrap();
        let mut jpg_buf = std::io::Cursor::new(Vec::new());
        dyn_img.write_to(&mut jpg_buf, image::ImageFormat::Jpeg).unwrap();

        fs::write(other.join("photo.jpg"), jpg_buf.get_ref()).unwrap();
        fs::write(other.join("art.png"), png_buf.get_ref()).unwrap();

        let (thumb_bytes, thumb_mime) =
            get_or_create_thumbnail(dir, "assets/other/art.png").unwrap();
        assert_eq!(thumb_mime, "image/webp");
        let decoded_thumb = image::load_from_memory(&thumb_bytes).unwrap();
        assert!(decoded_thumb.width() <= THUMB_MAX_DIM && decoded_thumb.height() <= THUMB_MAX_DIM);
        let thumbs_dir = dir.join(".uifumi").join("thumbs");
        assert!(thumbs_dir.is_dir());
        let (thumb_hit, _) = get_or_create_thumbnail(dir, "assets/other/art.png").unwrap();
        assert_eq!(thumb_bytes, thumb_hit);

        let opt_lossless = optimize_assets_webp_with_options(dir, true).unwrap();
        assert!(other.join("photo.jpg").exists(), "lossless mode skips JPEG");
        assert!(
            opt_lossless.converted <= 1,
            "lossless mode only considers PNG/BMP"
        );

        let opt_lossy = optimize_assets_webp_with_options(dir, false).unwrap();
        assert!(
            other.join("photo.webp").exists() || other.join("art.webp").exists(),
            "lossy mode converts eligible assets to smaller WebP: {opt_lossy:?}"
        );
    }
}
