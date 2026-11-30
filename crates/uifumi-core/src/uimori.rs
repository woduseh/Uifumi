use crate::{
    codec_charx::{
        normalize_zip_path, reconcile_card_assets, resolve_local_asset_path, CharxAsset,
    },
    codec_risup::strip_sensitive_keys,
    diagnose::parallel_map,
    sha256_file_hex, sha256_hex,
    workspace::{
        build_charx_doc_values, build_risum_doc_value, build_risup_doc_value, load_workspace,
        pack_to_bytes, read_raw_sidecar, scan_assets, unpack_bytes_to_dir, write_atomic,
        ArtifactKind,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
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

const MAX_UIMORI_IMAGE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriPushRequest {
    pub base_url: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub access_token: Option<String>,
    #[serde(default = "default_create_chat")]
    pub create_chat: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub force_rehash: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AssetStatEntry {
    pub size: u64,
    pub mtime_sec: u64,
    pub mtime_nsec: u32,
    pub sha256: String,
}

fn default_create_chat() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriPushResult {
    pub artifact_kind: ArtifactKind,
    pub title: String,
    pub target_id: String,
    pub created: bool,
    pub synced_in_place: bool,
    #[cfg_attr(test, ts(optional = nullable, type = "number | null"))]
    pub revision: Option<i64>,
    #[cfg_attr(test, ts(optional = nullable))]
    pub chat_id: Option<String>,
    #[cfg_attr(test, ts(type = "number"))]
    pub byte_size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriLinkState {
    pub base_url: String,
    pub resource_kind: String,
    pub target_id: String,
    pub title: String,
    #[cfg_attr(test, ts(optional = nullable, type = "number | null"))]
    pub last_revision: Option<i64>,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "Record<string, string>"))]
    pub asset_hashes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(test, ts(skip))]
    pub asset_stats: BTreeMap<String, AssetStatEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriLibraryItem {
    pub resource_kind: String,
    pub artifact_kind: ArtifactKind,
    pub id: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub revision: i64,
    pub title: String,
    pub subtitle: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriPullRequest {
    pub base_url: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub access_token: Option<String>,
    pub resource_kind: String,
    pub target_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriPullResult {
    pub workspace_dir: String,
    pub artifact_kind: ArtifactKind,
    pub title: String,
    pub target_id: String,
    #[cfg_attr(test, ts(optional = nullable, type = "number | null"))]
    pub revision: Option<i64>,
    #[cfg_attr(test, ts(type = "number"))]
    pub byte_size: u64,
}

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

fn extract_origin(base_url: &str) -> Result<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(UifumiError::Format(format!(
            "유효한 Uimori URL 형식이 아닙니다: {base_url}"
        )));
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || (scheme != "http" && scheme != "https") {
        return Err(UifumiError::Format(format!(
            "유효한 http/https Uimori URL이 아닙니다: {base_url}"
        )));
    }
    Ok(format!("{scheme}://{host}"))
}

fn validate_path_segment(id: &str, label: &str) -> Result<()> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || trimmed != id
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(UifumiError::Format(format!(
            "유효하지 않은 {label} 식별자입니다: {id}"
        )));
    }
    Ok(())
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

pub fn compute_workspace_asset_hashes_with_cache(
    workspace_dir: &Path,
    prev_stats: Option<&BTreeMap<String, AssetStatEntry>>,
    force_rehash: bool,
) -> (BTreeMap<String, String>, BTreeMap<String, AssetStatEntry>) {
    let Ok(assets) = scan_assets(workspace_dir) else {
        return (BTreeMap::new(), BTreeMap::new());
    };
    let now_ns = system_now_ns();
    let mut hashes = BTreeMap::new();
    let mut next_stats = BTreeMap::new();
    let mut to_hash: Vec<(String, PathBuf, u64, u64, u32)> = Vec::new();

    for a in assets {
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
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

    let computed: Vec<Option<(String, AssetStatEntry)>> =
        parallel_map(&to_hash, |(rel, full, size, mtime_sec, mtime_nsec)| {
            let sha = sha256_file_hex(full).ok()?;
            Some((
                rel.clone(),
                AssetStatEntry {
                    size: *size,
                    mtime_sec: *mtime_sec,
                    mtime_nsec: *mtime_nsec,
                    sha256: sha,
                },
            ))
        });

    for item in computed.into_iter().flatten() {
        hashes.insert(item.0.clone(), item.1.sha256.clone());
        next_stats.insert(item.0, item.1);
    }

    (hashes, next_stats)
}

pub fn compute_workspace_asset_hashes(workspace_dir: &Path) -> BTreeMap<String, String> {
    let existing = get_uimori_link(workspace_dir);
    let prev = existing.as_ref().map(|l| &l.asset_stats);
    let (hashes, _) = compute_workspace_asset_hashes_with_cache(workspace_dir, prev, false);
    hashes
}

pub fn get_uimori_link(workspace_dir: &Path) -> Option<UimoriLinkState> {
    let p = workspace_dir.join(".uifumi").join("uimori-link.json");
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

pub fn save_uimori_link(workspace_dir: &Path, state: &UimoriLinkState) -> Result<()> {
    let p = workspace_dir.join(".uifumi").join("uimori-link.json");
    let bytes = serde_json::to_vec_pretty(state)?;
    write_atomic(&p, &bytes)
}

struct HttpBytesResponse {
    status: u16,
    body: Vec<u8>,
    headers: BTreeMap<String, String>,
}

struct UimoriClient {
    agent: Agent,
    base: String,
    origin: String,
    cookies: BTreeMap<String, String>,
}

impl UimoriClient {
    fn new(base_url: &str) -> Result<Self> {
        let base = base_url.trim().trim_end_matches('/').to_string();
        let origin = extract_origin(&base)?;
        let tls_config = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .tls_config(tls_config)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(120)))
            .build();
        Ok(Self {
            agent: config.into(),
            base,
            origin,
            cookies: BTreeMap::new(),
        })
    }

    fn capture_cookie(&mut self, resp: &ureq::http::Response<ureq::Body>) {
        for val in resp.headers().get_all("set-cookie") {
            if let Ok(s) = val.to_str() {
                if let Some(pair) = s.split(';').next() {
                    if let Some((k, v)) = pair.trim().split_once('=') {
                        let key = k.trim();
                        if !key.is_empty() {
                            self.cookies.insert(key.to_string(), v.trim().to_string());
                        }
                    }
                }
            }
        }
    }

    fn cookie_header(&self) -> Option<String> {
        if self.cookies.is_empty() {
            return None;
        }
        Some(
            self.cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }

    fn collect_headers(resp: &ureq::http::Response<ureq::Body>) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for (name, val) in resp.headers() {
            if let Ok(s) = val.to_str() {
                map.insert(name.as_str().to_ascii_lowercase(), s.to_string());
            }
        }
        map
    }

    fn get_bytes(&mut self, path: &str) -> Result<HttpBytesResponse> {
        let url = format!("{}{path}", self.base);
        let mut req = self.agent.get(&url).header("Origin", &self.origin);
        if let Some(cookie) = self.cookie_header() {
            req = req.header("Cookie", &cookie);
        }
        let resp = req.call().map_err(|e| {
            UifumiError::Format(format!("Uimori 서버에 연결하지 못했습니다 ({url}): {e}"))
        })?;
        self.capture_cookie(&resp);
        let status = resp.status().as_u16();
        let headers = Self::collect_headers(&resp);
        let body = resp
            .into_body()
            .with_config()
            .limit(256 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| UifumiError::Format(format!("Uimori 응답 읽기 실패 ({url}): {e}")))?;
        Ok(HttpBytesResponse {
            status,
            body,
            headers,
        })
    }

    fn post_bytes(
        &mut self,
        path: &str,
        content_type: &str,
        payload: &[u8],
    ) -> Result<HttpBytesResponse> {
        let url = format!("{}{path}", self.base);
        let mut req = self
            .agent
            .post(&url)
            .header("Origin", &self.origin)
            .header("Content-Type", content_type);
        if let Some(cookie) = self.cookie_header() {
            req = req.header("Cookie", &cookie);
        }
        let resp = req.send(payload).map_err(|e| {
            UifumiError::Format(format!("Uimori 서버에 연결하지 못했습니다 ({url}): {e}"))
        })?;
        self.capture_cookie(&resp);
        let status = resp.status().as_u16();
        let headers = Self::collect_headers(&resp);
        let body = resp
            .into_body()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| UifumiError::Format(format!("Uimori 응답 읽기 실패 ({url}): {e}")))?;
        Ok(HttpBytesResponse {
            status,
            body,
            headers,
        })
    }

    fn post_json(&mut self, path: &str, payload: &Value) -> Result<HttpBytesResponse> {
        let bytes = serde_json::to_vec(payload)?;
        self.post_bytes(path, "application/json", &bytes)
    }

    fn ensure_authenticated(&mut self, access_token: Option<&str>) -> Result<()> {
        let session_resp = self.get_bytes("/api/session")?;
        let session_json = parse_json_or_err(&session_resp, "세션 확인")?;
        let required = session_json
            .get("required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let authenticated = session_json
            .get("authenticated")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if required && !authenticated {
            let token = access_token
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    UifumiError::Format(
                        "Uimori 접속 토큰이 필요합니다. 연결 설정에서 접속 토큰을 입력해 주세요."
                            .into(),
                    )
                })?;
            let login_resp = self.post_json("/api/session", &json!({ "token": token }))?;
            parse_json_or_err(&login_resp, "로그인")?;
        }
        Ok(())
    }
}

fn ensure_ok_status(resp: &HttpBytesResponse, step: &str) -> Result<()> {
    if resp.status == 401 {
        return Err(UifumiError::Format(
            "Uimori 인증이 필요합니다 (401). 연결 설정에서 접속 토큰을 확인해 주세요.".into(),
        ));
    }
    if resp.status < 200 || resp.status >= 300 {
        let body_str = String::from_utf8_lossy(&resp.body);
        let detail = serde_json::from_str::<Value>(&body_str)
            .ok()
            .and_then(|v| {
                v.get("message")
                    .or_else(|| v.get("error"))
                    .or_else(|| v.get("code"))
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| body_str.chars().take(240).collect());
        return Err(UifumiError::Format(format!(
            "Uimori {step} 실패 (HTTP {}): {detail}",
            resp.status
        )));
    }
    Ok(())
}

fn parse_json_or_err(resp: &HttpBytesResponse, step: &str) -> Result<Value> {
    ensure_ok_status(resp, step)?;
    serde_json::from_slice::<Value>(&resp.body).map_err(Into::into)
}

pub fn list_uimori_library(
    base_url: &str,
    access_token: Option<&str>,
) -> Result<Vec<UimoriLibraryItem>> {
    let mut client = UimoriClient::new(base_url)?;
    client.ensure_authenticated(access_token)?;

    let resp = client.get_bytes("/api/library?view=summary")?;
    let json = parse_json_or_err(&resp, "서재 목록 조회")?;
    let mut items = Vec::new();

    if let Some(contents) = json.get("contents").and_then(|v| v.as_array()) {
        for c in contents {
            let has_pkg = c
                .get("hasPackage")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !has_pkg {
                continue;
            }
            let id = c.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let ckind = c.get("kind").and_then(|v| v.as_str()).unwrap_or("bot");
            let artifact_kind = if ckind == "module" {
                ArtifactKind::Risum
            } else {
                ArtifactKind::Charx
            };
            let title = c
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("이름 없음")
                .to_string();
            let revision = c.get("revision").and_then(|v| v.as_i64()).unwrap_or(1);
            items.push(UimoriLibraryItem {
                resource_kind: "content".into(),
                artifact_kind,
                id,
                revision,
                title,
                subtitle: ckind.to_string(),
            });
        }
    }

    if let Some(presets) = json.get("promptPresets").and_then(|v| v.as_array()) {
        for p in presets {
            let id = p.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let title = p
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("이름 없음")
                .to_string();
            let revision = p.get("revision").and_then(|v| v.as_i64()).unwrap_or(1);
            let role = p.get("role").and_then(|v| v.as_str()).unwrap_or("main");
            items.push(UimoriLibraryItem {
                resource_kind: "prompt-preset".into(),
                artifact_kind: ArtifactKind::Risup,
                id,
                revision,
                title,
                subtitle: format!("preset · {role}"),
            });
        }
    }

    Ok(items)
}

fn detect_export_ext(resource_kind: &str, headers: &BTreeMap<String, String>, bytes: &[u8]) -> &'static str {
    if resource_kind == "prompt-preset" {
        return "risup";
    }
    if let Some(cd) = headers.get("content-disposition") {
        let lower = cd.to_ascii_lowercase();
        if lower.contains(".risum") {
            return "risum";
        }
        if lower.contains(".charx") {
            return "charx";
        }
        if lower.contains(".risup") {
            return "risup";
        }
    }
    if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        "charx"
    } else if bytes.first() == Some(&0x6F) {
        "risum"
    } else {
        "charx"
    }
}

pub fn pull_from_uimori(req: &UimoriPullRequest, target_dir: &Path) -> Result<UimoriPullResult> {
    validate_path_segment(&req.target_id, "Uimori 대상")?;
    let mut client = UimoriClient::new(&req.base_url)?;
    client.ensure_authenticated(req.access_token.as_deref())?;

    let is_preset = req.resource_kind == "prompt-preset";
    let path = if is_preset {
        format!("/api/prompt-presets/{}/risu-export", req.target_id)
    } else {
        format!("/api/content/{}/risu-export", req.target_id)
    };

    let resp = client.get_bytes(&path)?;
    ensure_ok_status(&resp, "내보내기")?;

    let revision = resp
        .headers
        .get("x-uimori-revision")
        .and_then(|s| s.trim().parse::<i64>().ok());
    let ext = detect_export_ext(&req.resource_kind, &resp.headers, &resp.body);
    let byte_size = resp.body.len() as u64;

    let summary = unpack_bytes_to_dir(ext, &req.target_id, &resp.body, target_dir)?;
    let (asset_hashes, asset_stats) = compute_workspace_asset_hashes_with_cache(target_dir, None, true);

    save_uimori_link(
        target_dir,
        &UimoriLinkState {
            base_url: client.base.clone(),
            resource_kind: if is_preset {
                "prompt-preset".into()
            } else {
                "content".into()
            },
            target_id: req.target_id.clone(),
            title: summary.name.clone(),
            last_revision: revision,
            asset_hashes,
            asset_stats,
        },
    )?;

    Ok(UimoriPullResult {
        workspace_dir: target_dir.to_string_lossy().to_string(),
        artifact_kind: summary.kind,
        title: summary.name,
        target_id: req.target_id.clone(),
        revision,
        byte_size,
    })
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
            preserved_embedded.push(entry);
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
        if detect_supported_uimori_image_mime(&bytes).is_none() {
            return Ok(None);
        }
        let sha = sha256_hex(&bytes);
        pending_reads.insert(asset.path.clone(), (sha, bytes));
    }

    let mut unique_uploads: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen_shas: HashSet<String> = HashSet::new();
    for (sha, bytes) in pending_reads.values() {
        if seen_shas.insert(sha.clone()) {
            unique_uploads.push((sha.clone(), bytes.clone()));
        }
    }

    let mut uploaded_blobs: HashMap<String, (String, String)> = HashMap::new();
    if unique_uploads.len() <= 1 {
        for (sha, bytes) in &unique_uploads {
            let resp = client.post_json(
                "/api/package-image-blobs",
                &json!({ "base64": B64.encode(bytes) }),
            )?;
            if resp.status == 400 {
                return Ok(None);
            }
            let parsed = parse_json_or_err(&resp, "에셋 이미지 업로드")?;
            let hash = parsed
                .get("hash")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori 이미지 업로드 응답에 hash가 없습니다.".into())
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
        let workers = unique_uploads.len().min(4);
        let next_idx = AtomicUsize::new(0);
        type UploadOutcome = Result<Option<(String, String, String)>>;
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
                        .timeout_connect(Some(Duration::from_secs(10)))
                        .timeout_global(Some(Duration::from_secs(120)))
                        .build()
                        .into();
                    let url = format!("{base_url}/api/package-image-blobs");
                    loop {
                        let i = next_ref.fetch_add(1, Ordering::Relaxed);
                        if i >= uploads_ref.len() {
                            break;
                        }
                        let (sha, bytes) = &uploads_ref[i];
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
                                    .limit(64 * 1024 * 1024)
                                    .read_to_vec()
                                {
                                    Ok(body) => {
                                        let http_resp = HttpBytesResponse {
                                            status,
                                            body,
                                            headers,
                                        };
                                        if http_resp.status == 400 {
                                            Ok(None)
                                        } else {
                                            parse_json_or_err(&http_resp, "에셋 이미지 업로드")
                                                .and_then(|parsed| {
                                                    let hash = parsed
                                                        .get("hash")
                                                        .and_then(|v| v.as_str())
                                                        .ok_or_else(|| {
                                                            UifumiError::Format(
                                                                "Uimori 이미지 업로드 응답에 hash가 없습니다."
                                                                    .into(),
                                                            )
                                                        })?
                                                        .to_string();
                                                    let mime = parsed
                                                        .get("mime")
                                                        .and_then(|v| v.as_str())
                                                        .unwrap_or("image/webp")
                                                        .to_string();
                                                    Ok(Some((sha.clone(), hash, mime)))
                                                })
                                        }
                                    }
                                    Err(e) => Err(UifumiError::Format(format!(
                                        "Uimori 응답 읽기 실패 ({url}): {e}"
                                    ))),
                                }
                            }
                            Err(e) => Err(UifumiError::Format(format!(
                                "Uimori 서버에 연결하지 못했습니다 ({url}): {e}"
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
            match item? {
                Some((sha, hash, mime)) => {
                    uploaded_blobs.insert(sha, (hash, mime));
                }
                None => return Ok(None),
            }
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
            let stubs: Vec<CharxAsset> = doc
                .assets
                .iter()
                .map(|a| CharxAsset {
                    path: a.path.clone(),
                    data: Vec::new(),
                })
                .collect();
            reconcile_card_assets(card, &stubs);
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

fn reconcile_risup_values(toggles_text: &str, existing_values: &Value) -> Value {
    let existing_obj = existing_values.as_object();
    let mut next = serde_json::Map::new();

    for raw_line in toggles_text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('=') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split('=').collect();
        if parts.len() < 2 {
            continue;
        }
        let key = parts[0].trim();
        if key.is_empty() {
            continue;
        }
        let kind = parts.get(2).map(|s| s.trim()).unwrap_or("check");
        if matches!(kind, "group" | "groupEnd" | "divider" | "caption") {
            continue;
        }

        let prev_str = existing_obj.and_then(|m| m.get(key)).map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Bool(b) => if *b { "1".into() } else { "0".into() },
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        });

        let resolved = match kind {
            "text" | "textarea" => prev_str.unwrap_or_default(),
            "select" => {
                let opt_str = parts.get(3..).map(|s| s.join("=")).unwrap_or_default();
                let opt_count = if opt_str.is_empty() {
                    0
                } else {
                    opt_str.split(',').count()
                };
                match prev_str.as_deref().and_then(|s| s.parse::<usize>().ok()) {
                    Some(idx) if opt_count > 0 && idx < opt_count => idx.to_string(),
                    _ => "0".to_string(),
                }
            }
            _ => match prev_str.as_deref() {
                Some("1" | "true") => "1".to_string(),
                _ => "0".to_string(),
            },
        };
        next.insert(key.to_string(), Value::String(resolved));
    }

    Value::Object(next)
}

fn try_in_place_sync(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    link: &UimoriLinkState,
    current_hashes: &BTreeMap<String, String>,
    current_stats: &BTreeMap<String, AssetStatEntry>,
) -> Result<Option<UimoriPushResult>> {
    validate_path_segment(&link.target_id, "Uimori 링크")?;
    let doc = load_workspace(workspace_dir)?;
    let raw = read_raw_sidecar(workspace_dir);

    match doc.kind {
        ArtifactKind::Risup => {
            if link.resource_kind != "prompt-preset" {
                return Ok(None);
            }
            let get_resp = client.get_bytes(&format!("/api/resources/prompt-preset/{}", link.target_id))?;
            if get_resp.status == 404 {
                return Ok(None);
            }
            let existing = parse_json_or_err(&get_resp, "프리셋 조회")?;
            let revision = existing.get("revision").and_then(|v| v.as_i64()).unwrap_or(1);
            let role = existing
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("main")
                .to_string();
            let mut program = existing.get("program").cloned().unwrap_or_else(|| json!({}));
            let raw_values = existing.get("values").cloned().unwrap_or_else(|| json!({}));
            let values = reconcile_risup_values(&doc.toggles, &raw_values);

            let mut updated_preset = build_risup_doc_value(&doc, &raw);
            strip_sensitive_keys(&mut updated_preset);
            if let Some(nrp) = program
                .get_mut("nativeRisuPreset")
                .and_then(|v| v.as_object_mut())
            {
                nrp.insert("preset".into(), updated_preset);
            } else {
                return Ok(None);
            }

            let save_payload = json!({
                "kind": "prompt-preset",
                "id": link.target_id,
                "expectedRevision": revision,
                "model": {
                    "title": doc.manifest.name,
                    "role": role,
                    "program": program,
                    "values": values
                }
            });
            let payload_bytes = serde_json::to_vec(&save_payload)?;
            let save_resp = client.post_bytes("/api/resources/save", "application/json", &payload_bytes)?;
            if save_resp.status == 404 {
                return Ok(None);
            }
            let saved = parse_json_or_err(&save_resp, "프리셋 인플레이스 반영")?;
            let next_rev = saved
                .pointer("/saved/revision")
                .and_then(|v| v.as_i64())
                .or(Some(revision + 1));

            save_uimori_link(
                workspace_dir,
                &UimoriLinkState {
                    base_url: client.base.clone(),
                    resource_kind: "prompt-preset".into(),
                    target_id: link.target_id.clone(),
                    title: doc.manifest.name.clone(),
                    last_revision: next_rev,
                    asset_hashes: current_hashes.clone(),
                    asset_stats: current_stats.clone(),
                },
            )?;

            Ok(Some(UimoriPushResult {
                artifact_kind: ArtifactKind::Risup,
                title: doc.manifest.name,
                target_id: link.target_id.clone(),
                created: false,
                synced_in_place: true,
                revision: next_rev,
                chat_id: None,
                byte_size: payload_bytes.len() as u64,
            }))
        }
        ArtifactKind::Charx | ArtifactKind::Risum => {
            if link.resource_kind != "content" {
                return Ok(None);
            }
            let get_resp = client.get_bytes(&format!("/api/resources/content/{}", link.target_id))?;
            if get_resp.status == 404 {
                return Ok(None);
            }
            let existing = parse_json_or_err(&get_resp, "콘텐츠 조회")?;
            let revision = existing.get("revision").and_then(|v| v.as_i64()).unwrap_or(1);
            let content_kind = existing
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or(if doc.kind == ArtifactKind::Risum {
                    "module"
                } else {
                    "bot"
                })
                .to_string();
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
                return Ok(None);
            }

            let assets_changed = current_hashes != &link.asset_hashes;

            if doc.kind == ArtifactKind::Charx {
                let (mut card_full, mod_full) = build_charx_doc_values(&doc, &raw);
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
                if let (Some(obj), Some(assets_val)) =
                    (next_mod_inner.as_object_mut(), existing_mod_assets)
                {
                    obj.insert("assets".into(), assets_val);
                }

                if assets_changed {
                    if let (Some(data_obj), Some(assets_val)) = (
                        card_full.get_mut("data").and_then(|v| v.as_object_mut()),
                        existing_card_assets,
                    ) {
                        data_obj.insert("assets".into(), assets_val);
                    }
                    if sync_content_assets_in_place(
                        client,
                        workspace_dir,
                        &doc,
                        &raw,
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
                } else if let (Some(data_obj), Some(assets_val)) = (
                    card_full.get_mut("data").and_then(|v| v.as_object_mut()),
                    existing_card_assets,
                ) {
                    data_obj.insert("assets".into(), assets_val);
                }

                let next_card_data = card_full
                    .get("data")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
                    native.insert("card".into(), next_card_data);
                    native.insert("module".into(), next_mod_inner);
                }
            } else {
                let mod_full = build_risum_doc_value(&doc, &raw);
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
                        &doc,
                        &raw,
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
                } else if let (Some(obj), Some(assets_val)) =
                    (next_mod_inner.as_object_mut(), existing_mod_assets)
                {
                    obj.insert("assets".into(), assets_val);
                }
                if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
                    native.insert("module".into(), next_mod_inner);
                }
            }

            if let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) {
                let source_bytes = serde_json::to_vec(native)?;
                native.insert("sourceHash".into(), Value::String(sha256_hex(&source_bytes)));
            }

            let description_summary = if doc.kind == ArtifactKind::Charx {
                doc.creator_notes.clone()
            } else {
                doc.description.clone()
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
            if save_resp.status == 404 {
                return Ok(None);
            }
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
                title: doc.manifest.name,
                target_id: link.target_id.clone(),
                created: false,
                synced_in_place: true,
                revision: next_rev,
                chat_id: None,
                byte_size: payload_bytes.len() as u64,
            }))
        }
    }
}

pub fn push_to_uimori(workspace_dir: &Path, req: &UimoriPushRequest) -> Result<UimoriPushResult> {
    let mut client = UimoriClient::new(&req.base_url)?;
    client.ensure_authenticated(req.access_token.as_deref())?;

    let existing_link = get_uimori_link(workspace_dir);
    let prev_stats = existing_link.as_ref().map(|l| &l.asset_stats);
    let (asset_hashes, asset_stats) =
        compute_workspace_asset_hashes_with_cache(workspace_dir, prev_stats, req.force_rehash);
    let same_server_link = existing_link
        .as_ref()
        .filter(|l| l.base_url.trim_end_matches('/') == client.base);

    if let Some(link) = same_server_link {
        if let Some(in_place) = try_in_place_sync(
            &mut client,
            workspace_dir,
            link,
            &asset_hashes,
            &asset_stats,
        )? {
            return Ok(in_place);
        }
    }

    let (file_name, kind, bytes) = pack_to_bytes(workspace_dir)?;
    let byte_size = bytes.len() as u64;

    match kind {
        ArtifactKind::Charx | ArtifactKind::Risum => {
            let upload_resp =
                client.post_bytes("/api/uploads", "application/octet-stream", &bytes)?;
            let upload_json = parse_json_or_err(&upload_resp, "파일 업로드")?;
            let upload_id = upload_json
                .get("uploadId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori 업로드 응답에 uploadId가 없습니다.".into())
                })?;

            let uimori_kind = if kind == ArtifactKind::Charx {
                "bot"
            } else {
                "module"
            };
            let source_obj = json!({ "name": file_name, "uploadId": upload_id });

            let prep_resp = client.post_json(
                "/api/risu-imports/prepare",
                &json!({ "source": source_obj, "kind": uimori_kind }),
            )?;
            let prep_json = parse_json_or_err(&prep_resp, "임포트 준비")?;
            let digest = prep_json
                .get("digest")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori prepare 응답에 digest가 없습니다.".into())
                })?;
            let title = prep_json
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(&file_name)
                .to_string();

            let create_chat = req.create_chat && kind == ArtifactKind::Charx && same_server_link.is_none();
            let mut apply_payload = json!({
                "idempotencyKey": Uuid::new_v4().to_string(),
                "digest": digest,
                "kind": uimori_kind,
                "source": { "name": file_name, "uploadId": upload_id },
                "createChat": create_chat,
                "allowPartial": true,
            });
            if let Some(pid) = prep_json.get("preparedId").and_then(|v| v.as_str()) {
                apply_payload
                    .as_object_mut()
                    .unwrap()
                    .insert("preparedId".into(), Value::String(pid.to_string()));
            }

            let apply_resp = client.post_json("/api/risu-imports/apply", &apply_payload)?;
            let apply_json = parse_json_or_err(&apply_resp, "임포트 반영")?;
            let target_id = apply_json
                .pointer("/receipt/items/0/id")
                .or_else(|| apply_json.pointer("/receipt/id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let created = apply_json
                .pointer("/receipt/created")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let chat_id = apply_json
                .pointer("/chat/id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            if !target_id.is_empty() {
                let _ = save_uimori_link(
                    workspace_dir,
                    &UimoriLinkState {
                        base_url: client.base.clone(),
                        resource_kind: "content".into(),
                        target_id: target_id.clone(),
                        title: title.clone(),
                        last_revision: Some(1),
                        asset_hashes,
                        asset_stats,
                    },
                );
            }

            Ok(UimoriPushResult {
                artifact_kind: kind,
                title,
                target_id,
                created,
                synced_in_place: false,
                revision: Some(1),
                chat_id,
                byte_size,
            })
        }
        ArtifactKind::Risup => {
            let source_obj = json!({
                "name": file_name,
                "base64": B64.encode(&bytes),
            });
            let prep_resp = client.post_json(
                "/api/risu-preset-imports/prepare",
                &json!({ "source": source_obj }),
            )?;
            let prep_json = parse_json_or_err(&prep_resp, "프리셋 준비")?;
            let digest = prep_json
                .get("digest")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori 프리셋 prepare 응답에 digest가 없습니다.".into())
                })?;
            let title = prep_json
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or(&file_name)
                .to_string();

            let apply_resp = client.post_json(
                "/api/risu-preset-imports/apply",
                &json!({
                    "idempotencyKey": Uuid::new_v4().to_string(),
                    "digest": digest,
                    "allowPartial": true,
                    "source": source_obj,
                }),
            )?;
            let apply_json = parse_json_or_err(&apply_resp, "프리셋 반영")?;
            let target_id = apply_json
                .pointer("/preset/id")
                .or_else(|| apply_json.pointer("/receipt/id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let created = apply_json
                .pointer("/receipt/created")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let rev = apply_json
                .pointer("/preset/revision")
                .and_then(|v| v.as_i64())
                .or(Some(1));

            if !target_id.is_empty() {
                let _ = save_uimori_link(
                    workspace_dir,
                    &UimoriLinkState {
                        base_url: client.base.clone(),
                        resource_kind: "prompt-preset".into(),
                        target_id: target_id.clone(),
                        title: title.clone(),
                        last_revision: rev,
                        asset_hashes,
                        asset_stats,
                    },
                );
            }

            Ok(UimoriPushResult {
                artifact_kind: kind,
                title,
                target_id,
                created,
                synced_in_place: false,
                revision: rev,
                chat_id: None,
                byte_size,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{init_workspace, save_workspace};
    use std::thread;

    #[test]
    fn pushes_charx_links_and_syncs_in_place_on_second_save() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "MockBot").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");
        let expected_origin = base_url.clone();

        let handle = thread::spawn(move || {
            for _ in 0..9 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock uimori push server timed out");
                let url = req.url().to_string();
                let origin_ok = req
                    .headers()
                    .iter()
                    .any(|h| h.field.equiv("Origin") && h.value.as_str() == expected_origin);
                assert!(origin_ok, "Origin header missing on {url}");

                let mut body_bytes = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body_bytes);

                let resp = match (req.method().as_str(), url.as_str()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":true,"authenticated":false}"#,
                    ),
                    ("POST", "/api/session") => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["token"], "secret-test-token");
                        tiny_http::Response::from_string(
                            r#"{"required":true,"authenticated":true}"#,
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Set-Cookie"[..],
                                &b"uimori_session=abc123; Path=/; HttpOnly"[..],
                            )
                            .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Set-Cookie"[..],
                                &b"uimori_csrf=xyz789; Path=/"[..],
                            )
                            .unwrap(),
                        )
                    }
                    ("POST", "/api/uploads") => {
                        let has_cookies = req.headers().iter().any(|h| {
                            h.field.equiv("Cookie")
                                && h.value.as_str().contains("uimori_session=abc123")
                                && h.value.as_str().contains("uimori_csrf=xyz789")
                        });
                        assert!(has_cookies, "Merged session cookies missing on upload");
                        tiny_http::Response::from_string(
                            r#"{"uploadId":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","bytes":100,"sha256":"abc"}"#,
                        )
                    }
                    ("POST", "/api/risu-imports/prepare") => tiny_http::Response::from_string(
                        r#"{"preparedId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","digest":"deadbeef","title":"MockBot"}"#,
                    ),
                    ("POST", "/api/risu-imports/apply") => tiny_http::Response::from_string(
                        r#"{"receipt":{"id":"rcpt_1","created":true,"items":[{"key":"bot","id":"bot_123"}]},"chat":{"id":"chat_456"}}"#,
                    ),
                    ("GET", "/api/resources/content/bot_123") => tiny_http::Response::from_string(
                        r#"{"id":"bot_123","revision":1,"kind":"bot","title":"MockBot","description":"","text":"","loading":"discoverable","relatedIds":[],"package":{"version":2,"nativeRisu":{"version":1,"card":{"name":"MockBot","assets":[]},"module":{"assets":[]},"assets":[],"sourceHash":"old"}}}"#,
                    ),
                    ("POST", "/api/resources/save") => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["kind"], "content");
                        assert_eq!(parsed["id"], "bot_123");
                        assert_eq!(parsed["expectedRevision"], 1);
                        assert_eq!(
                            parsed["model"]["package"]["nativeRisu"]["card"]["first_mes"],
                            "Updated line!"
                        );
                        tiny_http::Response::from_string(
                            r#"{"saved":{"id":"bot_123","revision":2},"created":false}"#,
                        )
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
        });

        let first = push_to_uimori(
            dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: Some("secret-test-token".into()),
                create_chat: true,
                force_rehash: false,
            },
        )
        .unwrap();
        assert_eq!(first.target_id, "bot_123");
        assert!(!first.synced_in_place);
        assert!(get_uimori_link(dir).is_some());

        let mut doc = load_workspace(dir).unwrap();
        doc.first_message = "Updated line!".into();
        save_workspace(dir, &doc).unwrap();

        let second = push_to_uimori(
            dir,
            &UimoriPushRequest {
                base_url,
                access_token: Some("secret-test-token".into()),
                create_chat: true,
                force_rehash: false,
            },
        )
        .unwrap();
        handle.join().unwrap();

        assert!(second.synced_in_place);
        assert_eq!(second.target_id, "bot_123");
        assert_eq!(second.revision, Some(2));
    }

    #[test]
    fn lists_and_pulls_charx_from_mock_uimori_library() {
        let src_stage = tempfile::tempdir().unwrap();
        let dst_stage = tempfile::tempdir().unwrap();
        let src_dir = src_stage.path();
        let dst_dir = dst_stage.path();
        init_workspace(src_dir, ArtifactKind::Charx, "LibraryBot").unwrap();
        let (_, _, charx_bytes) = pack_to_bytes(src_dir).unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        let handle = thread::spawn(move || {
            for _ in 0..4 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock uimori library server timed out");
                let url = req.url().to_string();
                let resp = match url.as_str() {
                    "/api/session" => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    "/api/library?view=summary" => tiny_http::Response::from_string(
                        r#"{"contents":[{"id":"bot_9","revision":3,"kind":"bot","title":"LibraryBot","hasPackage":true}],"promptPresets":[{"id":"pr_1","revision":2,"title":"Pheme","role":"main"}]}"#,
                    ),
                    "/api/content/bot_9/risu-export" => tiny_http::Response::from_data(charx_bytes.clone())
                        .with_header(
                            tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"3"[..])
                                .unwrap(),
                        )
                        .with_header(
                            tiny_http::Header::from_bytes(
                                &b"Content-Disposition"[..],
                                &b"attachment; filename=\"uimori.charx\""[..],
                            )
                            .unwrap(),
                        ),
                    other => panic!("Unexpected request: {other}"),
                };
                let _ = req.respond(resp);
            }
        });

        let list = list_uimori_library(&base_url, None).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "bot_9");
        assert_eq!(list[1].id, "pr_1");

        let pulled = pull_from_uimori(
            &UimoriPullRequest {
                base_url,
                access_token: None,
                resource_kind: "content".into(),
                target_id: "bot_9".into(),
            },
            dst_dir,
        )
        .unwrap();
        handle.join().unwrap();

        assert_eq!(pulled.title, "LibraryBot");
        assert_eq!(pulled.revision, Some(3));
        let link = get_uimori_link(dst_dir).expect("uimori link must be recorded");
        assert_eq!(link.target_id, "bot_9");
        assert_eq!(link.last_revision, Some(3));
    }

    #[test]
    fn https_request_uses_native_tls_without_panicking() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });

        let err = list_uimori_library(&format!("https://{addr}"), None).unwrap_err();
        handle.join().unwrap();

        match err {
            UifumiError::Format(msg) => {
                assert!(
                    msg.contains("Uimori 서버에 연결하지 못했습니다"),
                    "unexpected error message: {msg}"
                );
            }
            other => panic!("expected Format error, got: {other:?}"),
        }
    }

    #[test]
    fn incremental_asset_sync_uploads_only_changed_blobs_in_place() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "AssetBot").unwrap();

        let png_a: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 1];
        let png_b: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 2];
        let png_a_v2: Vec<u8> = vec![137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 3];
        fs::create_dir_all(dir.join("assets").join("icon")).unwrap();
        fs::create_dir_all(dir.join("assets").join("other")).unwrap();
        let icon_path = dir.join("assets").join("icon").join("main.png");
        let extra_path = dir.join("assets").join("other").join("smile.png");
        fs::write(&icon_path, &png_a).unwrap();

        let initial_hashes = compute_workspace_asset_hashes(dir);
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        save_uimori_link(
            dir,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "bot_assets_1".into(),
                title: "AssetBot".into(),
                last_revision: Some(1),
                asset_hashes: initial_hashes,
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        fs::write(&extra_path, &png_b).unwrap();

        let hash_a = "1".repeat(64);
        let hash_b = "2".repeat(64);
        let hash_a_v2 = "3".repeat(64);
        let hash_a_c = hash_a.clone();
        let hash_b_c = hash_b.clone();
        let hash_a_v2_c = hash_a_v2.clone();

        let handle = thread::spawn(move || {
            let mut blob_uploads = 0usize;
            let mut rev = 1i64;
            let mut stored_pkg = json!({
                "version": 2,
                "id": "bot_assets_1",
                "revision": 1,
                "title": "AssetBot",
                "description": "",
                "images": [{
                    "id": "image-0",
                    "title": "main",
                    "description": "원본 설명",
                    "blobHash": hash_a_c,
                    "mime": "image/webp",
                    "allowedUse": "both"
                }],
                "portraitImageId": "image-0",
                "lore": [],
                "nativeRisu": {
                    "version": 1,
                    "card": {
                        "name": "AssetBot",
                        "assets": [{
                            "type": "icon",
                            "uri": "embeded://assets/icon/main.png",
                            "name": "main",
                            "ext": "png"
                        }]
                    },
                    "module": { "assets": [] },
                    "assets": [{
                        "name": "main",
                        "uri": "embeded://assets/icon/main.png",
                        "imageId": "image-0"
                    }],
                    "sourceHash": "0".repeat(64)
                }
            });

            for _ in 0..8 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock asset sync server timed out");
                let url = req.url().to_string();
                let mut body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body);

                let resp = match (req.method().as_str(), url.as_str()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("GET", "/api/resources/content/bot_assets_1") => {
                        let doc = json!({
                            "id": "bot_assets_1",
                            "revision": rev,
                            "kind": "bot",
                            "title": "AssetBot",
                            "description": "",
                            "text": "",
                            "loading": "discoverable",
                            "relatedIds": [],
                            "package": stored_pkg,
                        });
                        tiny_http::Response::from_string(doc.to_string())
                    }
                    ("POST", "/api/package-image-blobs") => {
                        blob_uploads += 1;
                        let parsed: Value = serde_json::from_slice(&body).unwrap();
                        let decoded = B64
                            .decode(parsed["base64"].as_str().unwrap())
                            .unwrap();
                        let h = if decoded.last() == Some(&2) {
                            hash_b_c.clone()
                        } else {
                            hash_a_v2_c.clone()
                        };
                        tiny_http::Response::from_string(
                            json!({
                                "hash": h,
                                "mime": "image/webp",
                                "url": format!("/api/package-image-blobs/{h}")
                            })
                            .to_string(),
                        )
                    }
                    ("POST", "/api/resources/save") => {
                        let parsed: Value = serde_json::from_slice(&body).unwrap();
                        assert_eq!(parsed["id"], "bot_assets_1");
                        assert_eq!(parsed["expectedRevision"], rev);
                        stored_pkg = parsed["model"]["package"].clone();
                        rev += 1;
                        tiny_http::Response::from_string(
                            json!({ "saved": { "id": "bot_assets_1", "revision": rev }, "created": false })
                                .to_string(),
                        )
                    }
                    other => panic!("Unexpected request during incremental sync: {other:?}"),
                };
                let _ = req.respond(resp);
            }
            (blob_uploads, stored_pkg)
        });

        let add_res = push_to_uimori(
            dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: false,
                force_rehash: false,
            },
        )
        .unwrap();
        assert!(add_res.synced_in_place);
        assert_eq!(add_res.target_id, "bot_assets_1");
        assert_eq!(add_res.revision, Some(2));

        fs::write(&icon_path, &png_a_v2).unwrap();
        fs::remove_file(&extra_path).unwrap();

        let mod_del_res = push_to_uimori(
            dir,
            &UimoriPushRequest {
                base_url,
                access_token: None,
                create_chat: false,
                force_rehash: false,
            },
        )
        .unwrap();
        let (blob_uploads, final_pkg) = handle.join().unwrap();

        assert!(mod_del_res.synced_in_place);
        assert_eq!(mod_del_res.target_id, "bot_assets_1");
        assert_eq!(mod_del_res.revision, Some(3));
        assert_eq!(blob_uploads, 2);
        assert_eq!(final_pkg["portraitImageId"], "image-0");
        let final_imgs = final_pkg["images"].as_array().unwrap();
        assert_eq!(final_imgs.len(), 1);
        assert_eq!(final_imgs[0]["id"], "image-0");
        assert_eq!(final_imgs[0]["blobHash"], hash_a_v2);
        assert_eq!(final_imgs[0]["description"], "원본 설명");
    }

    #[test]
    fn parses_uifumi_deep_link_and_finds_linked_workspace() {
        let parsed = parse_uifumi_uri(
            "uifumi://open?url=https%3A%2F%2Fuimori.example.ts.net%2F&kind=content&id=bot_42&title=%EA%B3%A0%EC%84%9C%EA%B4%80&token=ignored",
        )
        .unwrap();
        assert_eq!(parsed.base_url, "https://uimori.example.ts.net");
        assert_eq!(parsed.resource_kind, "content");
        assert_eq!(parsed.target_id, "bot_42");
        assert_eq!(parsed.title.as_deref(), Some("고서관"));

        assert!(parse_uifumi_uri("http://open?url=http://127.0.0.1:4310&kind=content&id=a").is_none());
        assert!(parse_uifumi_uri("uifumi://open?url=http://127.0.0.1:4310&kind=evil&id=a").is_none());
        assert!(parse_uifumi_uri("uifumi://open?url=http://127.0.0.1:4310&kind=content&id=../bad").is_none());

        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("my-bot");
        init_workspace(&ws, ArtifactKind::Charx, "고서관").unwrap();
        save_uimori_link(
            &ws,
            &UimoriLinkState {
                base_url: "https://uimori.example.ts.net".into(),
                resource_kind: "content".into(),
                target_id: "bot_42".into(),
                title: "고서관".into(),
                last_revision: Some(5),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let found = find_linked_workspace(
            &[root.path().to_path_buf()],
            "https://uimori.example.ts.net/",
            "content",
            "bot_42",
        );
        assert_eq!(found.as_deref(), Some(ws.as_path()));
    }

    #[test]
    fn risup_in_place_sync_reconciles_values_and_surfaces_http_400_without_duplicating() {
        let reconciled = reconcile_risup_values(
            "=Group=group\nmode=모드=select=RP,소설\ncot=추론=check\nnote=메모=text\n=End=groupEnd\n",
            &json!({
                "removed_old_key": "1",
                "mode": "9",
                "cot": true,
                "note": "hello"
            }),
        );
        assert_eq!(
            reconciled,
            json!({
                "mode": "0",
                "cot": "1",
                "note": "hello"
            })
        );

        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Risup, "MockPreset").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        save_uimori_link(
            dir,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "prompt-preset".into(),
                target_id: "preset_existing".into(),
                title: "MockPreset".into(),
                last_revision: Some(1),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let handle = thread::spawn(move || {
            for _ in 0..3 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock preset server timed out");
                let resp = match (req.method().as_str(), req.url()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("GET", "/api/resources/prompt-preset/preset_existing") => {
                        tiny_http::Response::from_string(
                            r#"{"id":"preset_existing","revision":1,"role":"main","program":{"version":1,"nativeRisuPreset":{"version":1,"preset":{}}},"values":{"stale_key":"1"}}"#,
                        )
                    }
                    ("POST", "/api/resources/save") => tiny_http::Response::from_string(
                        r#"{"message":"validation failed"}"#,
                    )
                    .with_status_code(400),
                    other => panic!("Unexpected fallback request (should not duplicate!): {other:?}"),
                };
                let _ = req.respond(resp);
            }
        });

        let err = push_to_uimori(
            dir,
            &UimoriPushRequest {
                base_url,
                access_token: None,
                create_chat: false,
                force_rehash: false,
            },
        )
        .unwrap_err();
        handle.join().unwrap();
        assert!(err.to_string().contains("400"));
        assert_eq!(get_uimori_link(dir).unwrap().target_id, "preset_existing");
    }

    #[test]
    fn asset_stat_cache_reuses_old_entries_and_honors_force_rehash() {
        let stage = tempfile::tempdir().unwrap();
        let dir = stage.path();
        init_workspace(dir, ArtifactKind::Charx, "CacheBot").unwrap();
        let other = dir.join("assets").join("other");
        fs::create_dir_all(&other).unwrap();
        let img_path = other.join("sample.png");
        fs::write(&img_path, b"payload-v1").unwrap();

        std::thread::sleep(Duration::from_millis(80));
        let (hashes1, stats1) = compute_workspace_asset_hashes_with_cache(dir, None, false);
        let rel = "assets/other/sample.png";
        let real_hash = hashes1.get(rel).unwrap().clone();
        assert_eq!(stats1.get(rel).unwrap().sha256, real_hash);

        let mut poisoned_stats = stats1.clone();
        poisoned_stats.get_mut(rel).unwrap().sha256 = "cached_sentinel".into();

        let (hashes_cached, _) =
            compute_workspace_asset_hashes_with_cache(dir, Some(&poisoned_stats), false);
        assert_eq!(
            hashes_cached.get(rel).map(String::as_str),
            Some("cached_sentinel"),
            "unchanged aged file must reuse stat cache without re-reading"
        );

        let (hashes_forced, _) =
            compute_workspace_asset_hashes_with_cache(dir, Some(&poisoned_stats), true);
        assert_eq!(
            hashes_forced.get(rel).map(String::as_str),
            Some(real_hash.as_str()),
            "force_rehash must bypass stat cache"
        );
    }
}
