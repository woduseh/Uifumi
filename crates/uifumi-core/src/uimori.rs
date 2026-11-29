use crate::{
    codec_risup::strip_sensitive_keys,
    sha256_hex,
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
use std::{collections::BTreeMap, fs, path::Path, time::Duration};
use ureq::{
    tls::{RootCerts, TlsConfig, TlsProvider},
    Agent,
};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct UimoriPushRequest {
    pub base_url: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub access_token: Option<String>,
    #[serde(default = "default_create_chat")]
    pub create_chat: bool,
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

pub fn compute_workspace_asset_hashes(workspace_dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(assets) = scan_assets(workspace_dir) {
        for a in assets {
            let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Ok(bytes) = fs::read(&full) {
                out.insert(a.path, sha256_hex(&bytes));
            }
        }
    }
    out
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
    let asset_hashes = compute_workspace_asset_hashes(target_dir);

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

fn try_in_place_sync(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    link: &UimoriLinkState,
    current_hashes: &BTreeMap<String, String>,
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
            let values = existing.get("values").cloned().unwrap_or_else(|| json!({}));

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
            if save_resp.status == 400 || save_resp.status == 404 {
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
            if link.resource_kind != "content" || current_hashes != &link.asset_hashes {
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

            let Some(native) = pkg.get_mut("nativeRisu").and_then(|v| v.as_object_mut()) else {
                return Ok(None);
            };

            if doc.kind == ArtifactKind::Charx {
                let (card_full, mod_full) = build_charx_doc_values(&doc, &raw);
                let existing_card_assets = native
                    .get("card")
                    .and_then(|c| c.get("assets"))
                    .cloned();
                let existing_mod_assets = native
                    .get("module")
                    .and_then(|m| m.get("assets"))
                    .cloned();

                let mut next_card_data = card_full
                    .get("data")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if let (Some(obj), Some(assets_val)) =
                    (next_card_data.as_object_mut(), existing_card_assets)
                {
                    obj.insert("assets".into(), assets_val);
                }

                let mut next_mod_inner = mod_full
                    .get("module")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if let (Some(obj), Some(assets_val)) =
                    (next_mod_inner.as_object_mut(), existing_mod_assets)
                {
                    obj.insert("assets".into(), assets_val);
                }

                native.insert("card".into(), next_card_data);
                native.insert("module".into(), next_mod_inner);
            } else {
                let mod_full = build_risum_doc_value(&doc, &raw);
                let existing_mod_assets = native
                    .get("module")
                    .and_then(|m| m.get("assets"))
                    .cloned();
                let mut next_mod_inner = mod_full
                    .get("module")
                    .cloned()
                    .unwrap_or(mod_full);
                if let (Some(obj), Some(assets_val)) =
                    (next_mod_inner.as_object_mut(), existing_mod_assets)
                {
                    obj.insert("assets".into(), assets_val);
                }
                native.insert("module".into(), next_mod_inner);
            }

            let source_bytes = serde_json::to_vec(native)?;
            native.insert("sourceHash".into(), Value::String(sha256_hex(&source_bytes)));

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
            if save_resp.status == 400 || save_resp.status == 404 {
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

    let asset_hashes = compute_workspace_asset_hashes(workspace_dir);
    let existing_link = get_uimori_link(workspace_dir);
    let same_server_link = existing_link
        .as_ref()
        .filter(|l| l.base_url.trim_end_matches('/') == client.base);

    if let Some(link) = same_server_link {
        if let Some(in_place) = try_in_place_sync(&mut client, workspace_dir, link, &asset_hashes)? {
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
}
