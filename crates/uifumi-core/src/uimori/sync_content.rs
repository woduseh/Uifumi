use super::{
    client::{parse_json_or_err, HttpBytesResponse, UimoriClient},
    get_uimori_link, save_uimori_link, AssetStatEntry, UimoriLinkState, UimoriPushResult,
    MAX_UIMORI_IMAGE_BYTES,
};
use crate::{
    codec_charx::{
        normalize_zip_path, reconcile_card_asset_paths, resolve_local_asset_path,
    },
    diagnose::parallel_map,
    sha256_file_hex, sha256_hex,
    workspace::{
        build_charx_doc_values, build_risum_doc_value, scan_assets, ArtifactKind, RawSidecar,
        WorkspaceDocument,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use ureq::{
    tls::{RootCerts, TlsConfig, TlsProvider},
    Agent,
};
use uuid::Uuid;

fn detect_supported_uimori_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.is_empty() || bytes.len() > MAX_UIMORI_IMAGE_BYTES {
        return None;
    }
    if bytes.len() >= 8 && bytes[..8] == [137, 80, 78, 71, 13, 10, 26, 10] {
        return Some("image/png");
    }
    if bytes.len() >= 4
        && bytes[0] == 255
        && bytes[1] == 216
        && bytes[bytes.len() - 2] == 255
        && bytes[bytes.len() - 1] == 217
    {
        return Some("image/jpeg");
    }
    if bytes.len() >= 20 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        let riff_len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        let chunk = &bytes[12..16];
        if riff_len + 8 == bytes.len() && (chunk == b"VP8 " || chunk == b"VP8L" || chunk == b"VP8X")
        {
            return Some("image/webp");
        }
    }
    if bytes.len() >= 14
        && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a")
        && *bytes.last().unwrap_or(&0) == 0x3b
    {
        return Some("image/gif");
    }
    if bytes.len() >= 24 && &bytes[4..8] == b"ftyp" {
        let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
        if (24..=bytes.len()).contains(&box_size) {
            let major = &bytes[8..12];
            if major == b"avif" || major == b"avis" {
                return Some("image/avif");
            }
            let compat_count = (box_size - 16) / 4;
            for idx in 0..compat_count {
                let start = 16 + idx * 4;
                let brand = &bytes[start..start + 4];
                if brand == b"avif" || brand == b"avis" {
                    return Some("image/avif");
                }
            }
        }
    }
    None
}

fn mime_to_ext(mime: &str) -> &str {
    if mime == "image/jpeg" {
        "jpg"
    } else {
        mime.strip_prefix("image/").unwrap_or("webp")
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn is_embedded_module_uri(uri: &str) -> bool {
    uri.starts_with("embeded://__risu_module__/") || uri.starts_with("embedded://__risu_module__/")
}


const RACY_STAT_WINDOW_NS: u128 = 50_000_000;

fn file_mtime_parts(meta: &fs::Metadata) -> Option<(u64, u32)> {
    let dur = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((dur.as_secs(), dur.subsec_nanos()))
}

fn system_now_ns() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

type AssetHashes = (BTreeMap<String, String>, BTreeMap<String, AssetStatEntry>);

pub fn compute_workspace_asset_hashes_with_cache(
    workspace_dir: &Path,
    prev_stats: Option<&BTreeMap<String, AssetStatEntry>>,
    force_rehash: bool,
) -> AssetHashes {
    checked_asset_hashes(workspace_dir, prev_stats, force_rehash).unwrap_or_default()
}

pub(super) fn checked_asset_hashes(
    workspace_dir: &Path,
    prev_stats: Option<&BTreeMap<String, AssetStatEntry>>,
    force_rehash: bool,
) -> Result<AssetHashes> {
    let assets = scan_assets(workspace_dir)?;
    let now_ns = system_now_ns();
    let mut hashes = BTreeMap::new();
    let mut next_stats = BTreeMap::new();
    let mut to_hash: Vec<(String, PathBuf, u64, u64, u32)> = Vec::new();

    for a in assets {
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let meta = fs::metadata(&full)?;
        let size = meta.len();
        let (mtime_sec, mtime_nsec) = file_mtime_parts(&meta).unwrap_or((0, 0));
        let mtime_ns = (mtime_sec as u128) * 1_000_000_000 + (mtime_nsec as u128);
        let is_racy = now_ns.saturating_sub(mtime_ns) < RACY_STAT_WINDOW_NS;

        if !force_rehash && !is_racy {
            if let Some(cached) = prev_stats.and_then(|m| m.get(&a.path)) {
                if cached.size == size
                    && cached.mtime_sec == mtime_sec
                    && cached.mtime_nsec == mtime_nsec
                    && !cached.sha256.is_empty()
                {
                    hashes.insert(a.path.clone(), cached.sha256.clone());
                    next_stats.insert(a.path, cached.clone());
                    continue;
                }
            }
        }
        to_hash.push((a.path, full, size, mtime_sec, mtime_nsec));
    }

    let computed: Vec<Result<(String, AssetStatEntry)>> =
        parallel_map(&to_hash, |(rel, full, size, mtime_sec, mtime_nsec)| {
            let sha = sha256_file_hex(full)?;
            Ok((
                rel.clone(),
                AssetStatEntry {
                    size: *size,
                    mtime_sec: *mtime_sec,
                    mtime_nsec: *mtime_nsec,
                    sha256: sha,
                },
            ))
        });

    for item in computed {
        let item = item?;
        hashes.insert(item.0.clone(), item.1.sha256.clone());
        next_stats.insert(item.0, item.1);
    }

    Ok((hashes, next_stats))
}

pub fn compute_workspace_asset_hashes(workspace_dir: &Path) -> BTreeMap<String, String> {
    let existing = get_uimori_link(workspace_dir);
    let prev = existing.as_ref().map(|l| &l.asset_stats);
    let (hashes, _) = compute_workspace_asset_hashes_with_cache(workspace_dir, prev, false);
    hashes
}


struct ExistingAssetRef {
    name: String,
    uri: String,
    image_id: String,
}

#[allow(clippy::too_many_arguments)]
fn sync_content_assets_in_place(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    doc: &crate::workspace::WorkspaceDocument,
    raw: &crate::workspace::RawSidecar,
    link: &UimoriLinkState,
    current_hashes: &BTreeMap<String, String>,
    pkg: &mut Value,
    card_full: Option<&mut Value>,
    next_mod_inner: &mut Value,
) -> Result<Option<()>> {
    let existing_images: HashMap<String, Value> = pkg
        .get("images")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|img| {
                    let id = img.get("id").and_then(|v| v.as_str())?;
                    Some((id.to_string(), img.clone()))
                })
                .collect()
        })
        .unwrap_or_default();

    let existing_portrait = pkg
        .get("portraitImageId")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let existing_native_assets: Vec<ExistingAssetRef> = pkg
        .pointer("/nativeRisu/assets")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    Some(ExistingAssetRef {
                        name: item.get("name")?.as_str()?.to_string(),
                        uri: item.get("uri")?.as_str()?.to_string(),
                        image_id: item.get("imageId")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let mut by_local_path: HashMap<String, ExistingAssetRef> = HashMap::new();
    let mut by_name: HashMap<String, ExistingAssetRef> = HashMap::new();
    let mut preserved_embedded: Vec<ExistingAssetRef> = Vec::new();

    for entry in existing_native_assets {
        if is_embedded_module_uri(&entry.uri) {
            if !doc.assets.is_empty() {
                preserved_embedded.push(entry);
            }
            continue;
        }
        if let Some(local_path) = resolve_local_asset_path(&entry.uri) {
            by_local_path.entry(local_path).or_insert_with(|| ExistingAssetRef {
                name: entry.name.clone(),
                uri: entry.uri.clone(),
                image_id: entry.image_id.clone(),
            });
        }
        by_name.entry(entry.name.clone()).or_insert(entry);
    }

    let risum_path_map: HashMap<String, (&str, &str)> = raw
        .risum_asset_map
        .iter()
        .map(|rec| (normalize_zip_path(&rec.file_path), (rec.name.as_str(), rec.uri.as_str())))
        .collect();

    let mut pending_reads: HashMap<String, (String, Vec<u8>)> = HashMap::new();
    for asset in &doc.assets {
        let norm_path = normalize_zip_path(&asset.path);
        let unchanged = link.asset_hashes.contains_key(&asset.path)
            && link.asset_hashes.get(&asset.path) == current_hashes.get(&asset.path);
        let matched = if doc.kind == ArtifactKind::Charx {
            by_local_path.get(&norm_path)
        } else {
            risum_path_map
                .get(&norm_path)
                .and_then(|(name, _)| by_name.get(*name))
                .or_else(|| by_name.get(&asset.name))
        };
        if unchanged && matched.is_some_and(|m| existing_images.contains_key(&m.image_id)) {
            continue;
        }
        let full = workspace_dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let bytes = fs::read(&full)?;
        if bytes.is_empty() {
            return Err(UifumiError::Format(format!(
                "에셋 파일이 비어 있어 Uimori에 업로드할 수 없습니다: {}",
                asset.path
            )));
        }
        if bytes.len() > MAX_UIMORI_IMAGE_BYTES {
            return Err(UifumiError::Format(format!(
                "에셋 크기가 Uimori 이미지 업로드 한도(90 MiB)를 초과했습니다: {} ({} bytes)",
                asset.path,
                bytes.len()
            )));
        }
        if detect_supported_uimori_image_mime(&bytes).is_none() {
            return Err(UifumiError::Format(format!(
                "Uimori 인플레이스 이미지 업로드는 PNG·JPEG·WebP·GIF·AVIF만 지원합니다: {} (원격 에셋을 유지하려면 keep_remote_assets: true, 아카이브 전체 임포트가 필요하면 --create-new를 사용하세요)",
                asset.path
            )));
        }
        let sha = sha256_hex(&bytes);
        pending_reads.insert(asset.path.clone(), (sha, bytes));
    }

    let mut unique_uploads: Vec<(String, String, Vec<u8>)> = Vec::new();
    let mut seen_shas: HashSet<String> = HashSet::new();
    for (rel_path, (sha, bytes)) in &pending_reads {
        if seen_shas.insert(sha.clone()) {
            unique_uploads.push((rel_path.clone(), sha.clone(), bytes.clone()));
        }
    }

    let mut uploaded_blobs: HashMap<String, (String, String)> = HashMap::new();
    if unique_uploads.len() <= 1 {
        for (rel_path, sha, bytes) in &unique_uploads {
            let resp = client.post_json(
                "/api/package-image-blobs",
                &json!({ "base64": B64.encode(bytes) }),
            )?;
            let parsed = parse_json_or_err(&resp, &format!("에셋 이미지 업로드 ({rel_path})"))?;
            let hash = parsed
                .get("hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format(format!(
                        "Uimori 이미지 업로드 응답에 hash가 없습니다 ({rel_path})."
                    ))
                })?
                .to_string();
            let mime = parsed
                .get("mime")
                .and_then(|v| v.as_str())
                .unwrap_or("image/webp")
                .to_string();
            uploaded_blobs.insert(sha.clone(), (hash, mime));
        }
    } else {
        let base_url = client.base.clone();
        let origin = client.origin.clone();
        let cookie_hdr = client.cookie_header();
        let workers = unique_uploads.len().min(8);
        let next_idx = AtomicUsize::new(0);
        type UploadOutcome = Result<(String, String, String)>;
        let results: Mutex<Vec<UploadOutcome>> =
            Mutex::new(Vec::with_capacity(unique_uploads.len()));

        std::thread::scope(|s| {
            for _ in 0..workers {
                let base_url = base_url.clone();
                let origin = origin.clone();
                let cookie_hdr = cookie_hdr.clone();
                let uploads_ref = &unique_uploads;
                let next_ref = &next_idx;
                let results_ref = &results;
                s.spawn(move || {
                    let tls_config = TlsConfig::builder()
                        .provider(TlsProvider::NativeTls)
                        .root_certs(RootCerts::PlatformVerifier)
                        .build();
                    let agent: Agent = Agent::config_builder()
                        .tls_config(tls_config)
                        .http_status_as_error(false)
                        .max_redirects(0)
                        .timeout_connect(Some(Duration::from_secs(15)))
                        .timeout_global(Some(Duration::from_secs(300)))
                        .build()
                        .into();
                    let url = format!("{base_url}/api/package-image-blobs");
                    loop {
                        let i = next_ref.fetch_add(1, Ordering::Relaxed);
                        if i >= uploads_ref.len() {
                            break;
                        }
                        let (rel_path, sha, bytes) = &uploads_ref[i];
                        let payload = match serde_json::to_vec(&json!({ "base64": B64.encode(bytes) })) {
                            Ok(p) => p,
                            Err(e) => {
                                if let Ok(mut g) = results_ref.lock() {
                                    g.push(Err(e.into()));
                                }
                                break;
                            }
                        };
                        let mut req = agent
                            .post(&url)
                            .header("Origin", &origin)
                            .header("Content-Type", "application/json");
                        if let Some(ref c) = cookie_hdr {
                            req = req.header("Cookie", c);
                        }
                        let outcome = match req.send(&payload) {
                            Ok(resp) => {
                                let status = resp.status().as_u16();
                                let headers = UimoriClient::collect_headers(&resp);
                                match resp
                                    .into_body()
                                    .with_config()
                                    .limit(256 * 1024 * 1024)
                                    .read_to_vec()
                                {
                                    Ok(body) => {
                                        let http_resp = HttpBytesResponse {
                                            status,
                                            body,
                                            headers,
                                        };
                                        parse_json_or_err(
                                            &http_resp,
                                            &format!("에셋 이미지 업로드 ({rel_path})"),
                                        )
                                        .and_then(|parsed| {
                                            let hash = parsed
                                                .get("hash")
                                                .and_then(|v| v.as_str())
                                                .ok_or_else(|| {
                                                    UifumiError::Format(format!(
                                                        "Uimori 이미지 업로드 응답에 hash가 없습니다 ({rel_path})."
                                                    ))
                                                })?
                                                .to_string();
                                            let mime = parsed
                                                .get("mime")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("image/webp")
                                                .to_string();
                                            Ok((sha.clone(), hash, mime))
                                        })
                                    }
                                    Err(e) => Err(UifumiError::Format(format!(
                                        "Uimori 응답 읽기 실패 ({url}, {rel_path}): {e}"
                                    ))),
                                }
                            }
                            Err(e) => Err(UifumiError::Format(format!(
                                "Uimori 서버에 연결하지 못했습니다 ({url}, {rel_path}): {e}"
                            ))),
                        };
                        if let Ok(mut g) = results_ref.lock() {
                            g.push(outcome);
                        }
                    }
                });
            }
        });

        for item in results.into_inner().unwrap_or_else(|e| e.into_inner()) {
            let (sha, hash, mime) = item?;
            uploaded_blobs.insert(sha, (hash, mime));
        }
    }

    let mut next_images: Vec<Value> = Vec::new();
    let mut next_native_assets: Vec<Value> = Vec::new();
    let mut used_image_ids: HashSet<String> = HashSet::new();
    let mut risum_tuples: Vec<Value> = Vec::new();
    let mut portrait_candidates: Vec<(bool, String)> = Vec::new();

    if doc.kind == ArtifactKind::Charx {
        for emb in preserved_embedded {
            if let Some(img) = existing_images.get(&emb.image_id) {
                if used_image_ids.insert(emb.image_id.clone()) {
                    next_images.push(img.clone());
                }
                next_native_assets.push(json!({
                    "name": emb.name,
                    "uri": emb.uri,
                    "imageId": emb.image_id,
                }));
            }
        }
    }

    let mut has_main_icon = false;
    for asset in &doc.assets {
        let norm_path = normalize_zip_path(&asset.path);
        let unchanged = link.asset_hashes.contains_key(&asset.path)
            && link.asset_hashes.get(&asset.path) == current_hashes.get(&asset.path);
        let matched = if doc.kind == ArtifactKind::Charx {
            by_local_path.get(&norm_path)
        } else {
            risum_path_map
                .get(&norm_path)
                .and_then(|(name, _)| by_name.get(*name))
                .or_else(|| by_name.get(&asset.name))
        };

        if unchanged {
            if let Some(m) = matched {
                if let Some(existing_img) = existing_images.get(&m.image_id) {
                    if used_image_ids.insert(m.image_id.clone()) {
                        next_images.push(existing_img.clone());
                    }
                    let is_icon = norm_path.starts_with("assets/icon/");
                    if is_icon && m.name == "main" {
                        has_main_icon = true;
                    }
                    let allowed_use = existing_img
                        .get("allowedUse")
                        .and_then(|v| v.as_str())
                        .unwrap_or("both");
                    if allowed_use != "inline" && (is_icon || m.name == "main") {
                        portrait_candidates.push((is_icon && m.name == "main", m.image_id.clone()));
                    }
                    next_native_assets.push(json!({
                        "name": m.name,
                        "uri": m.uri,
                        "imageId": m.image_id,
                    }));
                    if doc.kind == ArtifactKind::Risum {
                        let ext = existing_img
                            .get("mime")
                            .and_then(|v| v.as_str())
                            .map(mime_to_ext)
                            .unwrap_or(if asset.ext.is_empty() { "webp" } else { &asset.ext });
                        risum_tuples.push(json!([m.name, m.uri, ext]));
                    }
                    continue;
                }
            }
        }

        let (sha, _) = pending_reads
            .get(&asset.path)
            .ok_or_else(|| UifumiError::Format(format!("에셋 읽기 실패: {}", asset.path)))?;
        let (server_hash, server_mime) = uploaded_blobs
            .get(sha)
            .ok_or_else(|| UifumiError::Format(format!("에셋 업로드 결과 누락: {}", asset.path)))?;

        let image_id = match matched {
            Some(m) if !used_image_ids.contains(&m.image_id) => m.image_id.clone(),
            _ => format!("img-{}", &Uuid::new_v4().simple().to_string()[..16]),
        };
        used_image_ids.insert(image_id.clone());

        let prev_img = existing_images.get(&image_id);
        let ext = mime_to_ext(server_mime);
        let is_icon = norm_path.starts_with("assets/icon/");
        let asset_name = if let Some(m) = matched {
            m.name.clone()
        } else if doc.kind == ArtifactKind::Charx && is_icon && !has_main_icon {
            has_main_icon = true;
            "main".to_string()
        } else {
            asset.name.clone()
        };
        if is_icon && asset_name == "main" {
            has_main_icon = true;
        }

        let uri = if doc.kind == ArtifactKind::Charx {
            matched
                .map(|m| m.uri.clone())
                .unwrap_or_else(|| format!("embeded://{norm_path}"))
        } else {
            matched
                .filter(|m| m.uri.starts_with("embeded://module-assets/"))
                .map(|m| m.uri.clone())
                .unwrap_or_else(|| format!("embeded://module-assets/{image_id}.{ext}"))
        };

        let allowed_use = prev_img
            .and_then(|v| v.get("allowedUse"))
            .and_then(|v| v.as_str())
            .unwrap_or("both");
        let description = prev_img
            .and_then(|v| v.get("description"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let title_raw = if asset_name.trim().is_empty() {
            "image"
        } else {
            asset_name.trim()
        };

        next_images.push(json!({
            "id": image_id,
            "title": truncate_chars(title_raw, 200),
            "description": description,
            "blobHash": server_hash,
            "mime": server_mime,
            "allowedUse": allowed_use,
        }));
        if allowed_use != "inline" && (is_icon || asset_name == "main") {
            portrait_candidates.push((is_icon && asset_name == "main", image_id.clone()));
        }
        next_native_assets.push(json!({
            "name": asset_name,
            "uri": uri,
            "imageId": image_id,
        }));
        if doc.kind == ArtifactKind::Risum {
            risum_tuples.push(json!([asset_name, uri, ext]));
        }
    }

    if doc.kind == ArtifactKind::Charx {
        if let Some(card) = card_full {
            reconcile_card_asset_paths(card, doc.assets.iter().map(|asset| asset.path.as_str()));
            let mut names_by_path = HashMap::<String, Vec<(&str, &str)>>::new();
            if let Some(rows) = card.pointer("/data/assets").and_then(Value::as_array) {
                for row in rows {
                    if let (Some(uri), Some(name)) = (row["uri"].as_str(), row["name"].as_str()) {
                        if let Some(path) = resolve_local_asset_path(uri) {
                            names_by_path.entry(path).or_default().push((uri, name));
                        }
                    }
                }
            }
            let mut bindings = Vec::new();
            for asset in next_native_assets {
                let names = asset["uri"].as_str()
                    .filter(|uri| !is_embedded_module_uri(uri))
                    .and_then(resolve_local_asset_path)
                    .and_then(|path| names_by_path.get(&path));
                if let Some(names) = names {
                    for (uri, name) in names {
                        bindings.push(json!({"name": name, "uri": uri, "imageId": asset["imageId"]}));
                    }
                } else {
                    bindings.push(asset);
                }
            }
            next_native_assets = bindings;
        }
    } else if let Some(obj) = next_mod_inner.as_object_mut() {
        obj.insert("assets".into(), Value::Array(risum_tuples));
    }

    let valid_portrait_ids: HashSet<String> = next_images
        .iter()
        .filter(|img| img.get("allowedUse").and_then(|v| v.as_str()) != Some("inline"))
        .filter_map(|img| img.get("id").and_then(|v| v.as_str()).map(String::from))
        .collect();

    let next_portrait = existing_portrait
        .filter(|id| valid_portrait_ids.contains(id))
        .or_else(|| {
            portrait_candidates
                .iter()
                .find(|(primary, _)| *primary)
                .or_else(|| portrait_candidates.first())
                .map(|(_, id)| id.clone())
        });

    if let Some(pkg_obj) = pkg.as_object_mut() {
        pkg_obj.insert("images".into(), Value::Array(next_images));
        match next_portrait {
            Some(pid) => {
                pkg_obj.insert("portraitImageId".into(), Value::String(pid));
            }
            None => {
                pkg_obj.remove("portraitImageId");
            }
        }
    }
    if let Some(native_obj) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
        native_obj.insert("assets".into(), Value::Array(next_native_assets));
    }
    Ok(Some(()))
}


fn norm_profile_key(s: &str) -> String {
    s.trim().to_lowercase()
}

fn reconcile_illustration_profiles(existing_container: Option<&Value>, next_container: &mut Value) {
    let Some(existing_arr) = existing_container
        .and_then(|c| c.pointer("/extensions/uimori/illustrationProfiles"))
        .and_then(|v| v.as_array())
    else {
        return;
    };
    let Some(next_arr) = next_container
        .pointer_mut("/extensions/uimori/illustrationProfiles")
        .and_then(|v| v.as_array_mut())
    else {
        return;
    };

    for entry in next_arr.iter_mut() {
        let Some(next_obj) = entry.as_object_mut() else {
            continue;
        };
        let next_id = next_obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let next_name = next_obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(norm_profile_key);

        let matched = next_id
            .as_deref()
            .and_then(|id| {
                existing_arr.iter().find_map(|cand| {
                    let obj = cand.as_object()?;
                    (obj.get("id").and_then(|v| v.as_str()) == Some(id)).then_some(obj)
                })
            })
            .or_else(|| {
                next_name.as_deref().and_then(|n| {
                    existing_arr.iter().find_map(|cand| {
                        let obj = cand.as_object()?;
                        obj.get("name")
                            .and_then(|v| v.as_str())
                            .is_some_and(|cn| norm_profile_key(cn) == n)
                            .then_some(obj)
                    })
                })
            });
        let Some(server_obj) = matched else {
            continue;
        };

        for field in ["referenceImageId", "referenceCrop"] {
            if !next_obj.contains_key(field) {
                if let Some(val) = server_obj.get(field) {
                    next_obj.insert(field.into(), val.clone());
                }
            }
        }

        if let (Some(next_outfits), Some(server_outfits)) = (
            next_obj.get_mut("outfits").and_then(|v| v.as_array_mut()),
            server_obj.get("outfits").and_then(|v| v.as_array()),
        ) {
            for slot in next_outfits.iter_mut() {
                let Some(next_slot) = slot.as_object_mut() else {
                    continue;
                };
                let slot_id = next_slot
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let slot_label = next_slot
                    .get("label")
                    .and_then(|v| v.as_str())
                    .map(norm_profile_key);

                let matched_slot = slot_id
                    .as_deref()
                    .and_then(|id| {
                        server_outfits.iter().find_map(|cand| {
                            let obj = cand.as_object()?;
                            (obj.get("id").and_then(|v| v.as_str()) == Some(id)).then_some(obj)
                        })
                    })
                    .or_else(|| {
                        slot_label.as_deref().and_then(|l| {
                            server_outfits.iter().find_map(|cand| {
                                let obj = cand.as_object()?;
                                obj.get("label")
                                    .and_then(|v| v.as_str())
                                    .is_some_and(|cl| norm_profile_key(cl) == l)
                                    .then_some(obj)
                            })
                        })
                    });
                let Some(server_slot) = matched_slot else {
                    continue;
                };

                for field in ["referenceRef", "referenceImageId", "referenceCrop"] {
                    if !next_slot.contains_key(field) {
                        if let Some(val) = server_slot.get(field) {
                            next_slot.insert(field.into(), val.clone());
                        }
                    }
                }
            }
        }
    }
}

fn preserve_unmanaged_uimori_extensions(
    existing_container: Option<&Value>,
    next_container: &mut Value,
    prefix: &str,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
) {
    let Some(existing_uimori) = existing_container
        .and_then(|c| c.pointer("/extensions/uimori"))
        .and_then(|v| v.as_object())
    else {
        return;
    };
    let Some(next_obj) = next_container.as_object_mut() else {
        return;
    };

    let profiles_key = format!("{prefix}.uimori.illustrationProfiles");
    let guide_key = format!("{prefix}.uimori.translationGuide");

    let keep_profiles = doc.illustration_profiles.is_none()
        && !raw.present_keys.contains(&profiles_key)
        && existing_uimori.contains_key("illustrationProfiles");
    let keep_guide = doc.translation_guide.is_none()
        && !raw.present_keys.contains(&guide_key)
        && existing_uimori.contains_key("translationGuide");

    if !keep_profiles && !keep_guide {
        return;
    }

    let exts = next_obj
        .entry("extensions".to_string())
        .or_insert_with(|| json!({}));
    if !exts.is_object() {
        *exts = json!({});
    }
    let uimori = exts
        .as_object_mut()
        .unwrap()
        .entry("uimori".to_string())
        .or_insert_with(|| json!({}));
    if !uimori.is_object() {
        *uimori = json!({});
    }
    let uimori_obj = uimori.as_object_mut().unwrap();
    if keep_profiles && !uimori_obj.contains_key("illustrationProfiles") {
        if let Some(val) = existing_uimori.get("illustrationProfiles") {
            uimori_obj.insert("illustrationProfiles".into(), val.clone());
        }
    }
    if keep_guide && !uimori_obj.contains_key("translationGuide") {
        if let Some(val) = existing_uimori.get("translationGuide") {
            uimori_obj.insert("translationGuide".into(), val.clone());
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sync_content_in_place(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    link: &UimoriLinkState,
    current_hashes: &BTreeMap<String, String>,
    current_stats: &BTreeMap<String, AssetStatEntry>,
    keep_remote_assets: bool,
    allow_empty_assets: bool,
    expected_revision: Option<i64>,
) -> Result<Option<UimoriPushResult>> {
    if link.resource_kind != "content" {
        return Ok(None);
    }
    let get_resp = client.get_bytes(&format!("/api/resources/content/{}", link.target_id))?;
    let existing = parse_json_or_err(&get_resp, "콘텐츠 조회")?;
    if super::is_native_work_content(&existing) {
        return Err(super::native_work_unsupported_error(&link.target_id));
    }
    let revision = super::resolve_sync_revision(&link.target_id, expected_revision, &existing)?;
    let content_kind = existing
        .get("kind")
        .and_then(|v| v.as_str())
        .ok_or_else(|| UifumiError::Format("서재 콘텐츠 종류를 확인할 수 없습니다.".into()))?
        .to_string();
    if !matches!((doc.kind, content_kind.as_str()),
        (ArtifactKind::Risum, "module") | (ArtifactKind::Charx, "bot" | "persona"))
        || doc.manifest.uimori_kind.as_ref().is_some_and(|k| k != &content_kind)
    {
        return Err(UifumiError::Format("공방 종류와 연결된 서재 콘텐츠 종류가 다릅니다.".into()));
    }
    let loading = existing
        .get("loading")
        .and_then(|v| v.as_str())
        .unwrap_or("discoverable")
        .to_string();
    let related_ids = existing
        .get("relatedIds")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let mut pkg = existing.get("package").cloned().unwrap_or_else(|| json!({}));

    if !pkg.get("nativeRisu").is_some_and(Value::is_object) {
        return Err(UifumiError::Format(format!(
            "서재 항목({})에 Risu 패키지(package.nativeRisu)가 없어 인플레이스 동기화할 수 없습니다. 네이티브 작품은 Uimori MCP(resource_read / resource_patch / resource_save)를 사용해 주세요.",
            link.target_id
        )));
    }

    let remote_asset_count = pkg
        .get("images")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0)
        .max(
            pkg.pointer("/nativeRisu/assets")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0),
        );
    if !keep_remote_assets && !allow_empty_assets && doc.assets.is_empty() && remote_asset_count > 0 {
        return Err(UifumiError::Format(format!(
            "로컬 assets/ 폴더가 비어 있는데 원격 서재 항목({})에 에셋 {}개가 있습니다. 원격 에셋을 유지하려면 --keep-remote-assets(keep_remote_assets: true), 원격 에셋을 모두 비우려면 --allow-empty-assets(allow_empty_assets: true)를 사용하세요.",
            link.target_id, remote_asset_count
        )));
    }

    let assets_changed =
        !keep_remote_assets && (allow_empty_assets || current_hashes != &link.asset_hashes);

    if doc.kind == ArtifactKind::Charx {
        let (mut card_full, mod_full) = build_charx_doc_values(doc, raw);
        let existing_card_assets = pkg
            .pointer("/nativeRisu/card/assets")
            .cloned();
        let existing_mod_assets = pkg
            .pointer("/nativeRisu/module/assets")
            .cloned();

        let mut next_mod_inner = mod_full
            .get("module")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if let Some(obj) = next_mod_inner.as_object_mut() {
            if allow_empty_assets && doc.assets.is_empty() {
                obj.insert("assets".into(), json!([]));
            } else if let Some(assets_val) = existing_mod_assets {
                obj.insert("assets".into(), assets_val);
            } else if keep_remote_assets {
                obj.insert("assets".into(), json!([]));
            }
        }

        if assets_changed {
            if let Some(existing) = existing_card_assets.and_then(|v| v.as_array().cloned()) {
                let mut bindings = existing;
                let known: HashSet<_> = bindings.iter()
                    .filter_map(|v| v["uri"].as_str().and_then(resolve_local_asset_path))
                    .collect();
                if let Some(rows) = card_full.pointer("/data/assets").and_then(Value::as_array) {
                    bindings.extend(rows.iter().filter(|row| {
                        row["uri"].as_str().and_then(resolve_local_asset_path)
                            .is_some_and(|path| !known.contains(&path))
                    }).cloned());
                }
                card_full["data"]["assets"] = Value::Array(bindings);
            }
            if sync_content_assets_in_place(
                client,
                workspace_dir,
                doc,
                raw,
                link,
                current_hashes,
                &mut pkg,
                Some(&mut card_full),
                &mut next_mod_inner,
            )?
            .is_none()
            {
                return Ok(None);
            }
        } else if let Some(data_obj) = card_full.get_mut("data").and_then(|v| v.as_object_mut()) {
            if let Some(assets_val) = existing_card_assets {
                data_obj.insert("assets".into(), assets_val);
            } else if keep_remote_assets {
                data_obj.remove("assets");
            }
        }

        let mut next_card_data = card_full
            .get("data")
            .cloned()
            .unwrap_or_else(|| json!({}));
        preserve_unmanaged_uimori_extensions(
            pkg.pointer("/nativeRisu/card"),
            &mut next_card_data,
            "card",
            doc,
            raw,
        );
        reconcile_illustration_profiles(
            pkg.pointer("/nativeRisu/card"),
            &mut next_card_data,
        );
        let keep_module = pkg
            .pointer("/nativeRisu/module")
            .is_some_and(Value::is_object)
            || raw.module_json.is_some()
            || !doc.lua_triggers.is_empty()
            || !doc.regex_scripts.is_empty()
            || !doc.trigger_scripts.is_empty()
            || !doc.toggles.is_empty();
        if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
            native.insert("card".into(), next_card_data);
            if keep_module {
                native.insert("module".into(), next_mod_inner);
            }
        }
    } else {
        let mod_full = build_risum_doc_value(doc, raw);
        let existing_mod_assets = pkg
            .pointer("/nativeRisu/module/assets")
            .cloned();
        let mut next_mod_inner = mod_full
            .get("module")
            .cloned()
            .unwrap_or(mod_full);
        if assets_changed {
            if sync_content_assets_in_place(
                client,
                workspace_dir,
                doc,
                raw,
                link,
                current_hashes,
                &mut pkg,
                None,
                &mut next_mod_inner,
            )?
            .is_none()
            {
                return Ok(None);
            }
        } else if let Some(obj) = next_mod_inner.as_object_mut() {
            if let Some(assets_val) = existing_mod_assets {
                obj.insert("assets".into(), assets_val);
            } else if keep_remote_assets {
                obj.insert("assets".into(), json!([]));
            }
        }
        preserve_unmanaged_uimori_extensions(
            pkg.pointer("/nativeRisu/module"),
            &mut next_mod_inner,
            "risum",
            doc,
            raw,
        );
        reconcile_illustration_profiles(
            pkg.pointer("/nativeRisu/module"),
            &mut next_mod_inner,
        );
        if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
            native.insert("module".into(), next_mod_inner);
        }
    }

    if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
        let source_bytes = serde_json::to_vec(native)?;
        native.insert("sourceHash".into(), Value::String(sha256_hex(&source_bytes)));
    }

    let description_summary = if doc.kind == ArtifactKind::Charx {
        truncate_chars(&doc.creator_notes, 4000)
    } else {
        truncate_chars(&doc.description, 4000)
    };

    let save_payload = json!({
        "kind": "content",
        "id": link.target_id,
        "expectedRevision": revision,
        "model": {
            "kind": content_kind,
            "title": doc.manifest.name,
            "description": description_summary,
            "text": doc.description,
            "loading": loading,
            "relatedIds": related_ids,
            "package": pkg
        }
    });
    let payload_bytes = serde_json::to_vec(&save_payload)?;
    let save_resp = client.post_bytes("/api/resources/save", "application/json", &payload_bytes)?;
    let saved = parse_json_or_err(&save_resp, "콘텐츠 인플레이스 반영")?;
    let next_rev = saved
        .pointer("/saved/revision")
        .and_then(|v| v.as_i64())
        .or(Some(revision + 1));

    save_uimori_link(
        workspace_dir,
        &UimoriLinkState {
            base_url: client.base.clone(),
            resource_kind: "content".into(),
            target_id: link.target_id.clone(),
            title: doc.manifest.name.clone(),
            last_revision: next_rev,
            asset_hashes: current_hashes.clone(),
            asset_stats: current_stats.clone(),
        },
    )?;

    Ok(Some(UimoriPushResult {
        artifact_kind: doc.kind,
        title: doc.manifest.name.clone(),
        target_id: link.target_id.clone(),
        created: false,
        synced_in_place: true,
        revision: next_rev,
        chat_id: None,
        byte_size: payload_bytes.len() as u64,
    }))
}
