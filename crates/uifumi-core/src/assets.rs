use crate::{
    codec_charx::{detect_magic_ext, sanitize_ext, sanitize_rel_path, update_asset_bindings},
    refactor::{rewrite_asset_refs_in_doc, AssetRefReplacement, AssetRenameReport},
    store::WorkspaceEdit,
    workspace::{
        read_raw_bytes, sanitize_slug, scan_assets, write_atomic, ArtifactKind, AssetEntry,
        RawSidecar, RisumAssetRecord, WorkspaceDocument,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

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

/// 공방 에셋 원본 바이트와 MIME 타입을 반환합니다(`preview(mode="full")` 용도).
pub fn read_asset_original(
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
    Ok((fs::read(&full_path)?, mime_for_ext(&norm_rel)))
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

pub fn list_workspace_assets(workspace_dir: &Path) -> Result<Vec<AssetEntry>> {
    scan_assets(workspace_dir)
}

pub fn optimize_assets_webp(workspace_dir: &Path) -> Result<WebpOptimizeReport> {
    optimize_assets_webp_with_options(workspace_dir, false)
}

// The originals of optimized/deleted assets stay on the same volume until the text CAS commits.
#[derive(Default)]
pub(crate) struct PendingAssets {
    staging: Option<tempfile::TempDir>,
    moved: Vec<(PathBuf, PathBuf)>,
    written: Vec<(PathBuf, String, Option<Vec<u8>>)>,
}

fn move_asset(from: &Path, to: &Path) -> Result<()> {
    if to.try_exists()? {
        return Err(UifumiError::Format(format!(
            "같은 이름의 에셋이 이미 존재합니다: {}",
            to.display()
        )));
    }
    fs::rename(from, to)?;
    Ok(())
}

impl PendingAssets {
    fn move_file(&mut self, from: &Path, to: &Path) -> Result<()> {
        move_asset(from, to)?;
        self.moved.push((from.to_owned(), to.to_owned()));
        Ok(())
    }

    fn park(&mut self, workspace_dir: &Path, from: &Path) -> Result<PathBuf> {
        if self.staging.is_none() {
            let parent = workspace_dir.join(".uifumi");
            fs::create_dir_all(&parent)?;
            self.staging = Some(
                tempfile::Builder::new()
                    .prefix("assets-")
                    .tempdir_in(parent)?,
            );
        }
        let dir = self.staging.as_ref().expect("initialized");
        let backup = dir.path().join(self.moved.len().to_string());
        self.move_file(from, &backup)?;
        Ok(backup)
    }

    fn create(&mut self, dest: &Path, bytes: &[u8]) -> Result<()> {
        let mut file = tempfile::Builder::new()
            .prefix(".uifumi-")
            .suffix(".tmp")
            .tempfile_in(dest.parent().expect("asset with parent"))?;
        file.write_all(bytes)?;
        file.persist_noclobber(dest).map_err(|e| e.error)?;
        self.written
            .push((dest.to_owned(), crate::sha256_hex(bytes), None));
        Ok(())
    }

    fn save_raw(
        &mut self,
        workspace_dir: &Path,
        original: Option<Vec<u8>>,
        raw: &RawSidecar,
    ) -> Result<()> {
        if read_raw_bytes(workspace_dir)? != original {
            return Err(UifumiError::Format(
                "에셋 작업 중 .uifumi/raw.json 파일이 변경되었습니다.".into(),
            ));
        }
        let path = workspace_dir.join(".uifumi/raw.json");
        let bytes = serde_json::to_vec_pretty(raw)?;
        write_atomic(&path, &bytes)?;
        self.written
            .push((path, crate::sha256_hex(&bytes), original));
        Ok(())
    }

    pub(crate) fn commit(mut self) {
        self.written.clear();
        self.moved.clear();
    }
}

impl Drop for PendingAssets {
    fn drop(&mut self) {
        for (path, hash, previous) in self.written.drain(..).rev() {
            if crate::sha256_file_hex(&path).as_ref().ok() != Some(&hash) {
                continue;
            }
            let restored = match previous {
                Some(bytes) => write_atomic(&path, &bytes),
                None => fs::remove_file(&path).map_err(UifumiError::from),
            };
            if let Err(err) = restored {
                eprintln!("에셋 작업 복구 실패 ({}): {err}", path.display());
            }
        }
        for (original, current) in self.moved.drain(..).rev() {
            if let Err(err) = move_asset(&current, &original) {
                if let Some(dir) = self.staging.take() {
                    eprintln!("복구용 원본 보관 위치: {}", dir.keep().display());
                }
                eprintln!(
                    "에셋 작업 복구 실패 ({} → {}): {err}",
                    current.display(),
                    original.display()
                );
            }
        }
    }
}

fn asset_sidecar(workspace_dir: &Path) -> Result<(RawSidecar, Option<Vec<u8>>)> {
    let bytes = read_raw_bytes(workspace_dir)?;
    let raw = bytes
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?
        .unwrap_or_default();
    Ok((raw, bytes))
}

fn update_asset_path(raw: &mut RawSidecar, old: &str, new: Option<&str>) -> bool {
    let mut changed = raw
        .card
        .as_mut()
        .is_some_and(|card| update_asset_bindings(card, old, new));
    raw.risum_asset_map.retain_mut(|rec| {
        if rec.file_path != old {
            return true;
        }
        changed = true;
        let Some(new_path) = new else { return false };
        let new_file = Path::new(new_path);
        if new_file.file_stem() != Path::new(old).file_stem() {
            rec.name = new_file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        rec.ext = new_file
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        rec.file_path = new_path.to_owned();
        true
    });
    changed
}

fn asset_replacement(old: &str, new: &str) -> AssetRefReplacement {
    let src = Path::new(old);
    let dst = Path::new(new);
    AssetRefReplacement {
        old_stem: src
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        new_stem: dst
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        old_filename: src
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        new_filename: dst
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        old_rel: old.to_string(),
        new_rel: new.to_string(),
    }
}

struct WebpPlan {
    source: AssetEntry,
    source_hash: String,
    destination: String,
    bytes: Vec<u8>,
    saved: u64,
}

fn plan_webp(assets: &[AssetEntry], workspace_dir: &Path, lossless: bool) -> Result<Vec<WebpPlan>> {
    let candidates: Vec<_> = assets
        .iter()
        .filter(|a| !a.is_icon && is_webp_candidate_ext(&a.ext, lossless))
        .filter(|a| !workspace_dir.join(&a.path).with_extension("webp").exists())
        .collect();
    let encoded = crate::diagnose::parallel_map(&candidates, |&asset| -> Result<_> {
        let path = Path::new(&asset.path);
        let original = fs::read(workspace_dir.join(path))?;
        let Ok(img) = image::load_from_memory(&original) else {
            return Ok(None);
        };
        let Some(bytes) = encode_webp_image(&img, lossless, DEFAULT_WEBP_LOSSY_QUALITY)
            .filter(|b| b.len() < original.len())
        else {
            return Ok(None);
        };
        Ok(Some(WebpPlan {
            source: asset.clone(),
            source_hash: crate::sha256_hex(&original),
            destination: path.with_extension("webp").to_string_lossy().into_owned(),
            saved: (original.len() - bytes.len()) as u64,
            bytes,
        }))
    });
    let mut targets = HashSet::new();
    let mut plan = Vec::new();
    for item in encoded {
        if let Some(item) = item? {
            if targets.insert(item.destination.to_lowercase()) {
                plan.push(item);
            }
        }
    }
    Ok(plan)
}

pub(crate) fn stage_webp(
    workspace_dir: &Path,
    doc: &mut WorkspaceDocument,
    lossless: bool,
) -> Result<(WebpOptimizeReport, PendingAssets)> {
    let (mut raw, original) = asset_sidecar(workspace_dir)?;
    let assets = scan_assets(workspace_dir)?;
    let plan = plan_webp(&assets, workspace_dir, lossless)?;
    let mut pending = PendingAssets::default();
    let mut changed = false;
    let mut report = WebpOptimizeReport {
        scanned: assets.len(),
        converted: plan.len(),
        saved_bytes: 0,
        details: Vec::new(),
        renamed_paths: Vec::new(),
        updated_files: Vec::new(),
    };
    let mut replacements = Vec::new();
    for item in plan {
        let old = &item.source.path;
        let new = &item.destination;
        pending.create(&workspace_dir.join(new), &item.bytes)?;
        let backup = pending.park(workspace_dir, &workspace_dir.join(old))?;
        if crate::sha256_file_hex(&backup)? != item.source_hash {
            return Err(UifumiError::Format(format!(
                "변환 중 원본 에셋이 변경되었습니다: {old}"
            )));
        }
        changed |= update_asset_path(&mut raw, old, Some(new));
        report.saved_bytes += item.saved;
        report
            .details
            .push(format!("{old} -> {new} (-{} bytes)", item.saved));
        report.renamed_paths.push((old.clone(), new.clone()));
        replacements.push(asset_replacement(old, new));
        for alias in &item.source.aliases {
            if !alias
                .to_lowercase()
                .ends_with(&format!(".{}", item.source.ext))
            {
                replacements.push(AssetRefReplacement {
                    old_filename: format!("{alias}.{}", item.source.ext),
                    new_filename: format!("{alias}.webp"),
                    old_stem: String::new(),
                    new_stem: String::new(),
                    old_rel: String::new(),
                    new_rel: String::new(),
                });
            }
        }
    }
    if changed {
        pending.save_raw(workspace_dir, original, &raw)?;
    }
    doc.assets = scan_assets(workspace_dir)?;
    if !replacements.is_empty() {
        report.updated_files = rewrite_asset_refs_in_doc(doc, &replacements).0;
    }
    Ok((report, pending))
}

pub fn optimize_assets_webp_in_doc(
    workspace_dir: &Path,
    doc: &mut WorkspaceDocument,
    lossless: bool,
) -> Result<WebpOptimizeReport> {
    let (report, pending) = stage_webp(workspace_dir, doc, lossless)?;
    pending.commit();
    Ok(report)
}

pub fn optimize_assets_webp_with_options(
    workspace_dir: &Path,
    lossless: bool,
) -> Result<WebpOptimizeReport> {
    let mut edit = WorkspaceEdit::load(workspace_dir)?;
    let (report, pending) = stage_webp(workspace_dir, &mut edit.document, lossless)?;
    if !report.updated_files.is_empty() {
        edit.save(workspace_dir)?;
    }
    pending.commit();
    Ok(report)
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

pub fn validate_asset_subdir(subdir: &str) -> Result<String> {
    let normalized = subdir.trim().replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(UifumiError::Format(format!(
            "잘못된 에셋 하위 폴더입니다(절대 경로 불가): '{subdir}'"
        )));
    }
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "assets" {
        return Ok("other".to_string());
    }
    let without_root = trimmed.strip_prefix("assets/").unwrap_or(trimmed);
    if without_root.is_empty() {
        return Ok("other".to_string());
    }
    let safe = sanitize_rel_path(&format!("assets/{without_root}"))?;
    let rel_sub = safe.strip_prefix("assets/").ok_or_else(|| {
        UifumiError::Format(format!("잘못된 에셋 하위 폴더입니다: '{subdir}'"))
    })?;
    Ok(rel_sub.to_string())
}

pub fn preview_optimize_assets_webp(workspace_dir: &Path, lossless: bool) -> Result<Vec<String>> {
    Ok(plan_webp(&scan_assets(workspace_dir)?, workspace_dir, lossless)?
        .into_iter()
        .map(|item| item.source.path)
        .collect())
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

struct PreparedImportAsset {
    orig_stem: String,
    final_bytes: Vec<u8>,
    final_ext: String,
    did_webp: bool,
    saved: u64,
}

fn prepare_import(
    filename: &str,
    bytes: &[u8],
    convert_webp: bool,
    lossless: bool,
) -> PreparedImportAsset {
    let path = Path::new(filename);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("asset");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .and_then(sanitize_ext)
        .unwrap_or_else(|| detect_magic_ext(bytes).to_string());
    let (final_bytes, final_ext, saved) =
        maybe_convert_to_webp(bytes, &ext, convert_webp, lossless);
    PreparedImportAsset {
        orig_stem: sanitize_slug(stem, "asset"),
        final_bytes,
        did_webp: final_ext == "webp" && ext != "webp",
        final_ext,
        saved,
    }
}

fn import_prepared(
    workspace_dir: &Path,
    sub: &str,
    prepared: Vec<PreparedImportAsset>,
) -> Result<AssetImportReport> {
    let (mut raw, original) = asset_sidecar(workspace_dir)?;
    let mut pending = PendingAssets::default();
    let mut report = AssetImportReport {
        imported: Vec::with_capacity(prepared.len()),
        converted_webp: 0,
        saved_bytes: 0,
    };
    if !prepared.is_empty() {
        fs::create_dir_all(workspace_dir.join("assets").join(sub))?;
    }
    for item in prepared {
        let mut stem = item.orig_stem.clone();
        let mut counter = 2usize;
        let mut rel = format!("assets/{sub}/{stem}.{}", item.final_ext);
        while workspace_dir.join(&rel).try_exists()? {
            stem = format!("{}_{counter}", item.orig_stem);
            rel = format!("assets/{sub}/{stem}.{}", item.final_ext);
            counter += 1;
        }
        pending.create(&workspace_dir.join(&rel), &item.final_bytes)?;
        if raw.kind == Some(ArtifactKind::Risum) {
            raw.risum_asset_map.push(RisumAssetRecord {
                name: stem,
                ext: item.final_ext,
                file_path: rel.clone(),
                uri: String::new(),
                extra: Vec::new(),
            });
        }
        report.imported.push(rel);
        report.converted_webp += usize::from(item.did_webp);
        report.saved_bytes += item.saved;
    }
    if !report.imported.is_empty() && raw.kind == Some(ArtifactKind::Risum) {
        pending.save_raw(workspace_dir, original, &raw)?;
    }
    pending.commit();
    Ok(report)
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
    let sub = validate_asset_subdir(subdir)?;
    let missing: Vec<_> = source_paths
        .iter()
        .filter(|p| !Path::new(p).is_file())
        .cloned()
        .collect();
    if !missing.is_empty() {
        return Err(UifumiError::Format(format!(
            "입고할 원본 파일을 찾을 수 없습니다: {}",
            missing.join(", ")
        )));
    }
    let prepared = crate::diagnose::parallel_map(source_paths, |p| -> Result<_> {
        let filename = Path::new(p)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("asset.png");
        Ok(prepare_import(
            filename,
            &fs::read(p)?,
            convert_webp,
            lossless,
        ))
    });
    import_prepared(
        workspace_dir,
        &sub,
        prepared.into_iter().collect::<Result<_>>()?,
    )
}

pub fn import_asset_bytes(
    workspace_dir: &Path,
    items: &[UploadedAssetBytes],
    subdir: &str,
    convert_webp: bool,
) -> Result<AssetImportReport> {
    import_asset_bytes_with_options(workspace_dir, items, subdir, convert_webp, false)
}

fn strip_data_uri_base64(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        if let Some((meta, payload)) = rest.split_once(',') {
            if meta.to_ascii_lowercase().contains(";base64") {
                return payload.trim();
            }
        }
    }
    trimmed
}

pub fn import_asset_bytes_with_options(
    workspace_dir: &Path,
    items: &[UploadedAssetBytes],
    subdir: &str,
    convert_webp: bool,
    lossless: bool,
) -> Result<AssetImportReport> {
    let sub = validate_asset_subdir(subdir)?;
    let prepared = items
        .iter()
        .map(|item| {
            let bytes = B64
                .decode(strip_data_uri_base64(&item.data_base64))
                .map_err(|e| UifumiError::Format(format!("에셋 Base64 디코딩 실패: {e}")))?;
            Ok(prepare_import(
                &item.filename,
                &bytes,
                convert_webp,
                lossless,
            ))
        })
        .collect::<Result<_>>()?;
    import_prepared(workspace_dir, &sub, prepared)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchAssetRenameReport {
    pub renamed: Vec<(String, String)>,
    pub updated_files: Vec<String>,
    pub occurrences: usize,
}

fn checked_source(
    workspace_dir: &Path,
    source: &str,
    seen: &mut HashSet<String>,
) -> Result<String> {
    let rel = sanitize_rel_path(source)?;
    if !rel.starts_with("assets/") {
        return Err(UifumiError::Format(format!(
            "잘못된 에셋 경로입니다: {source}"
        )));
    }
    if !seen.insert(rel.to_lowercase()) {
        return Err(UifumiError::Format(format!(
            "중복된 에셋 경로입니다: {rel}"
        )));
    }
    let file = workspace_dir.join(&rel);
    if !file.is_file() {
        return Err(UifumiError::Format(format!(
            "에셋 파일을 찾을 수 없습니다: {rel}"
        )));
    }
    if file.is_symlink()
        || !fs::canonicalize(&file)?.starts_with(fs::canonicalize(workspace_dir)?.join("assets"))
    {
        return Err(UifumiError::Format(format!(
            "공방 에셋 폴더 밖의 파일입니다: {rel}"
        )));
    }
    Ok(rel)
}

pub fn plan_asset_renames(
    workspace_dir: &Path,
    renames: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    crate::workspace::load_workspace(workspace_dir)?;
    checked_renames(workspace_dir, renames)
}

fn checked_renames(
    workspace_dir: &Path,
    renames: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    let mut sources = HashSet::new();
    let mut targets = HashSet::new();
    let mut plan = Vec::with_capacity(renames.len());
    for (old, requested) in renames {
        let source = checked_source(workspace_dir, old, &mut sources)?;
        let stem = Path::new(requested)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(requested);
        let clean = sanitize_slug(stem, "");
        if clean.is_empty() {
            return Err(UifumiError::Format("새 에셋 이름이 비어 있습니다.".into()));
        }
        let ext = Path::new(&source)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let parent = source.rsplit_once('/').expect("checked assets/ prefix").0;
        let dest = format!("{parent}/{clean}.{ext}");
        let new_file = workspace_dir.join(&dest);
        if !targets.insert(dest.to_lowercase())
            || (dest != source
                && new_file.try_exists()?
                && (!dest.eq_ignore_ascii_case(&source)
                    || fs::canonicalize(&new_file)?
                        != fs::canonicalize(workspace_dir.join(&source))?))
        {
            return Err(UifumiError::Format(format!(
                "같은 이름의 에셋이 이미 존재합니다: {dest}"
            )));
        }
        plan.push((source, dest));
    }
    Ok(plan)
}

fn stage_renames(
    workspace_dir: &Path,
    doc: &mut WorkspaceDocument,
    renames: &[(String, String)],
) -> Result<(BatchAssetRenameReport, PendingAssets)> {
    let renamed = checked_renames(workspace_dir, renames)?;
    let (mut raw, original) = asset_sidecar(workspace_dir)?;
    let mut changed = false;
    let mut pending = PendingAssets::default();
    let mut replacements = Vec::new();
    for (old, new) in &renamed {
        if old == new {
            continue;
        }
        let mut from = workspace_dir.join(old);
        if old.eq_ignore_ascii_case(new) {
            from = pending.park(workspace_dir, &from)?;
        }
        pending.move_file(&from, &workspace_dir.join(new))?;
        changed |= update_asset_path(&mut raw, old, Some(new));
        replacements.push(asset_replacement(old, new));
    }
    if changed {
        pending.save_raw(workspace_dir, original, &raw)?;
    }
    doc.assets = scan_assets(workspace_dir)?;
    let (updated_files, occurrences) = rewrite_asset_refs_in_doc(doc, &replacements);
    Ok((
        BatchAssetRenameReport {
            renamed,
            updated_files,
            occurrences,
        },
        pending,
    ))
}

pub fn rename_workspace_assets_batch_in_doc(
    workspace_dir: &Path,
    doc: &mut WorkspaceDocument,
    renames: &[(String, String)],
) -> Result<BatchAssetRenameReport> {
    let (report, pending) = stage_renames(workspace_dir, doc, renames)?;
    pending.commit();
    Ok(report)
}

impl BatchAssetRenameReport {
    fn into_single(self) -> AssetRenameReport {
        AssetRenameReport {
            path: self.renamed.into_iter().next().expect("one rename").1,
            updated_files: self.updated_files,
            occurrences: self.occurrences,
        }
    }
}

pub(crate) fn stage_rename(
    workspace_dir: &Path,
    doc: &mut WorkspaceDocument,
    rel_path: &str,
    new_stem: &str,
) -> Result<(AssetRenameReport, PendingAssets)> {
    let (batch, pending) = stage_renames(
        workspace_dir,
        doc,
        &[(rel_path.to_string(), new_stem.to_string())],
    )?;
    Ok((batch.into_single(), pending))
}

pub fn rename_workspace_asset_in_doc(
    workspace_dir: &Path,
    doc: &mut WorkspaceDocument,
    rel_path: &str,
    new_stem: &str,
) -> Result<AssetRenameReport> {
    let (report, pending) = stage_rename(workspace_dir, doc, rel_path, new_stem)?;
    pending.commit();
    Ok(report)
}

pub fn rename_workspace_assets_batch(
    workspace_dir: &Path,
    renames: &[(String, String)],
) -> Result<BatchAssetRenameReport> {
    let mut edit = WorkspaceEdit::load(workspace_dir)?;
    let (report, pending) = stage_renames(workspace_dir, &mut edit.document, renames)?;
    if report.occurrences > 0 {
        edit.save(workspace_dir)?;
    }
    pending.commit();
    Ok(report)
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
    Ok(batch.into_single())
}

pub fn plan_asset_deletes(workspace_dir: &Path, rel_paths: &[String]) -> Result<Vec<String>> {
    crate::workspace::load_raw_sidecar(workspace_dir)?;
    checked_deletes(workspace_dir, rel_paths)
}

fn checked_deletes(workspace_dir: &Path, rel_paths: &[String]) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    rel_paths
        .iter()
        .map(|p| checked_source(workspace_dir, p, &mut seen))
        .collect()
}

pub fn delete_workspace_assets_batch(
    workspace_dir: &Path,
    rel_paths: &[String],
) -> Result<Vec<String>> {
    let deleted = checked_deletes(workspace_dir, rel_paths)?;
    let (mut raw, original) = asset_sidecar(workspace_dir)?;
    let mut changed = false;
    let mut pending = PendingAssets::default();
    for rel in &deleted {
        pending.park(workspace_dir, &workspace_dir.join(rel))?;
        changed |= update_asset_path(&mut raw, rel, None);
    }
    if changed {
        pending.save_raw(workspace_dir, original, &raw)?;
    }
    pending.commit();
    Ok(deleted)
}

pub fn delete_workspace_asset(workspace_dir: &Path, rel_path: &str) -> Result<()> {
    delete_workspace_assets_batch(workspace_dir, &[rel_path.to_string()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::init_workspace;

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
