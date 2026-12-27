use super::{
    client::{parse_json_or_err, UimoriClient},
    get_uimori_link, AssetStatEntry, LinkedWorkspace, UimoriPushRequest,
};
use crate::{
    diagnose::parallel_map,
    sha256_file_hex, sha256_hex,
    workspace::{scan_assets, ArtifactKind, AssetEntry},
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_UIMORI_IMAGE_BYTES: usize = 90 * 1024 * 1024;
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
    scan_assets(workspace_dir)
        .and_then(|assets| checked_asset_hashes(workspace_dir, &assets, prev_stats, force_rehash))
        .unwrap_or_default()
}

pub(super) fn checked_asset_hashes(
    workspace_dir: &Path,
    assets: &[AssetEntry],
    prev_stats: Option<&BTreeMap<String, AssetStatEntry>>,
    force_rehash: bool,
) -> Result<AssetHashes> {
    let snapshot = snapshot_assets(workspace_dir, assets, prev_stats, force_rehash, None)?;
    Ok((snapshot.hashes, snapshot.stats))
}

pub(super) struct AssetSnapshot {
    pub(super) hashes: BTreeMap<String, String>,
    pub(super) stats: BTreeMap<String, AssetStatEntry>,
    staged: StagedImages,
}

// Keep one snapshot per digest until the remote bindings are known. A single
// spool bounds memory even when hundreds of small images change together.
struct StagedImages {
    data: tempfile::SpooledTempFile,
    by_digest: HashMap<String, ImageSpan>,
}

#[derive(Clone, Copy)]
struct ImageSpan {
    offset: u64,
    len: usize,
    supported: bool,
}

impl Default for StagedImages {
    fn default() -> Self {
        Self {
            data: crate::archive_io::archive_spool(),
            by_digest: HashMap::new(),
        }
    }
}

impl StagedImages {
    fn stage(&mut self, digest: &str, bytes: &[u8]) -> Result<ImageSpan> {
        if let Some(&span) = self.by_digest.get(digest) {
            return Ok(span);
        }
        let span = ImageSpan {
            offset: self.data.stream_position()?,
            len: bytes.len(),
            supported: detect_supported_uimori_image_mime(bytes).is_some(),
        };
        self.data.write_all(bytes)?;
        self.by_digest.insert(digest.to_owned(), span);
        Ok(span)
    }
}

pub(super) fn preview_change_count(
    workspace_dir: &Path,
    linked: &LinkedWorkspace,
    req: &UimoriPushRequest,
) -> Result<usize> {
    if req.keep_remote_assets {
        return Ok(0);
    }
    let snapshot = snapshot_assets(
        workspace_dir,
        &linked.doc.assets,
        Some(&linked.link.asset_stats),
        req.force_rehash,
        None,
    )?;
    Ok(snapshot
        .hashes
        .iter()
        .filter(|(path, sha)| linked.link.asset_hashes.get(*path) != Some(*sha))
        .count())
}

impl AssetSnapshot {
    pub(super) fn uploads<'a>(&mut self, workspace_dir: &'a Path) -> ImageUploads<'a> {
        ImageUploads {
            workspace_dir,
            staged: std::mem::take(&mut self.staged),
            pending: HashMap::new(),
        }
    }

    pub(super) fn for_push(
        workspace_dir: &Path,
        linked: &LinkedWorkspace,
        req: &UimoriPushRequest,
    ) -> Result<Self> {
        if req.keep_remote_assets {
            return Ok(Self {
                hashes: linked.link.asset_hashes.clone(),
                stats: linked.link.asset_stats.clone(),
                staged: StagedImages::default(),
            });
        }
        snapshot_assets(
            workspace_dir,
            &linked.doc.assets,
            Some(&linked.link.asset_stats),
            req.force_rehash,
            (linked.doc.kind != ArtifactKind::Risup).then_some(&linked.link.asset_hashes),
        )
    }
}

fn asset_changed_error(path: &str) -> UifumiError {
    UifumiError::Format(format!(
        "동기화 중 에셋이 변경되었습니다. 파일을 확인하고 다시 시도하세요: {path}"
    ))
}

fn snapshot_assets(
    workspace_dir: &Path,
    assets: &[AssetEntry],
    prev_stats: Option<&BTreeMap<String, AssetStatEntry>>,
    force_rehash: bool,
    stage_changes_from: Option<&BTreeMap<String, String>>,
) -> Result<AssetSnapshot> {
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
                    next_stats.insert(a.path.clone(), cached.clone());
                    continue;
                }
            }
        }
        to_hash.push((a.path.clone(), full, size, mtime_sec, mtime_nsec));
    }

    let staged = Mutex::new(StagedImages::default());
    let computed: Vec<Result<(String, AssetStatEntry)>> =
        parallel_map(&to_hash, |(rel, full, size, mtime_sec, mtime_nsec)| {
            let sha = match stage_changes_from {
                Some(previous) if *size <= MAX_UIMORI_IMAGE_BYTES as u64 => {
                    // The remote GET can take long enough for another edit. Hash and upload
                    // the very same bytes so the next sync can still see that edit.
                    let bytes = fs::read(full)?;
                    if bytes.len() as u64 != *size {
                        return Err(asset_changed_error(rel));
                    }
                    let digest = sha256_hex(&bytes);
                    if previous.get(rel) != Some(&digest) {
                        staged.lock().unwrap().stage(&digest, &bytes)?;
                    }
                    digest
                }
                _ => sha256_file_hex(full)?,
            };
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

    Ok(AssetSnapshot {
        hashes,
        stats: next_stats,
        staged: staged.into_inner().unwrap(),
    })
}

pub fn compute_workspace_asset_hashes(workspace_dir: &Path) -> BTreeMap<String, String> {
    let existing = get_uimori_link(workspace_dir);
    let prev = existing.as_ref().map(|l| &l.asset_stats);
    let (hashes, _) = compute_workspace_asset_hashes_with_cache(workspace_dir, prev, false);
    hashes
}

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

struct PendingImage<'a> {
    path: &'a str,
    span: ImageSpan,
}

pub(super) struct UploadedImage {
    pub(super) hash: String,
    pub(super) mime: String,
}

pub(super) struct ImageUploads<'a> {
    workspace_dir: &'a Path,
    staged: StagedImages,
    pending: HashMap<&'a str, PendingImage<'a>>,
}

impl<'a> ImageUploads<'a> {
    pub(super) fn prepare(&mut self, path: &'a str, size: u64, digest: &'a str) -> Result<()> {
        if self.pending.contains_key(digest) {
            return Ok(());
        }
        if size == 0 {
            return Err(UifumiError::Format(format!(
                "에셋 파일이 비어 있어 Uimori에 업로드할 수 없습니다: {path}"
            )));
        }
        if size > MAX_UIMORI_IMAGE_BYTES as u64 {
            return Err(UifumiError::Format(format!(
                "에셋 크기가 Uimori 이미지 업로드 한도(90 MiB)를 초과했습니다: {path} ({size} bytes)"
            )));
        }
        let span = match self.staged.by_digest.get(digest) {
            Some(&span) => span,
            None => {
                // An unchanged file can still need an upload if its remote image is missing.
                let bytes = fs::read(self.workspace_dir.join(path))?;
                if sha256_hex(&bytes) != digest {
                    return Err(asset_changed_error(path));
                }
                self.staged.stage(digest, &bytes)?
            }
        };
        if !span.supported {
            return Err(UifumiError::Format(format!(
                "Uimori 인플레이스 이미지 업로드는 PNG·JPEG·WebP·GIF·AVIF만 지원합니다: {path} (원격 에셋을 유지하려면 keep_remote_assets: true, 아카이브 전체 임포트가 필요하면 --create-new를 사용하세요)"
            )));
        }
        self.pending.insert(digest, PendingImage { path, span });
        Ok(())
    }

    pub(super) fn send(self, client: &mut UimoriClient) -> Result<HashMap<&'a str, UploadedImage>> {
        let images = self.pending;
        let data = Mutex::new(self.staged.data);
        if images.len() <= 1 {
            return images
                .into_iter()
                .map(|(digest, image)| Ok((digest, upload_image(client, image, &data)?)))
                .collect();
        }
        let worker_count = images.len().min(8);
        let mut pending: Vec<_> = images.into_iter().collect();
        pending.sort_unstable_by_key(|(_, image)| std::cmp::Reverse(image.span.offset));
        let queue = Mutex::new(pending);
        std::thread::scope(|scope| {
            let mut workers = Vec::with_capacity(worker_count);
            for _ in 0..worker_count {
                let mut client = client.upload_worker();
                let queue = &queue;
                let data = &data;
                workers.push(scope.spawn(move || {
                    let mut results = Vec::new();
                    loop {
                        let Some((digest, image)) = queue.lock().unwrap().pop() else {
                            break;
                        };
                        let uploaded = upload_image(&mut client, image, data)
                            .inspect_err(|_| queue.lock().unwrap().clear())?;
                        results.push((digest, uploaded));
                    }
                    Ok::<_, UifumiError>(results)
                }));
            }
            let mut uploaded = HashMap::new();
            for worker in workers {
                uploaded.extend(worker.join().unwrap()?);
            }
            Ok(uploaded)
        })
    }
}

fn upload_image(
    client: &mut UimoriClient,
    image: PendingImage<'_>,
    data: &Mutex<tempfile::SpooledTempFile>,
) -> Result<UploadedImage> {
    let PendingImage { path, span } = image;
    let mut bytes = vec![0; span.len];
    {
        let mut source = data.lock().unwrap();
        source.seek(SeekFrom::Start(span.offset))?;
        source.read_exact(&mut bytes)?;
    }
    // Standard base64 never needs JSON escaping. Encode directly into the request
    // body and release the raw bytes before waiting for the server.
    const PREFIX: &str = "{\"base64\":\"";
    const SUFFIX: &str = "\"}";
    let mut payload =
        String::with_capacity(PREFIX.len() + bytes.len().div_ceil(3) * 4 + SUFFIX.len());
    payload.push_str(PREFIX);
    B64.encode_string(bytes, &mut payload);
    payload.push_str(SUFFIX);
    let step = format!("에셋 이미지 업로드 ({path})");
    let response = client
        .post_bytes(
            "/api/package-image-blobs",
            "application/json",
            payload.as_bytes(),
        )
        .map_err(|e| UifumiError::Format(format!("{step}: {e}")))?;
    let parsed = parse_json_or_err(&response, &step)?;
    let hash = parsed["hash"].as_str().ok_or_else(|| {
        UifumiError::Format(format!(
            "Uimori 이미지 업로드 응답에 hash가 없습니다 ({path})."
        ))
    })?;
    Ok(UploadedImage {
        hash: hash.to_string(),
        mime: parsed["mime"].as_str().unwrap_or("image/webp").to_string(),
    })
}
