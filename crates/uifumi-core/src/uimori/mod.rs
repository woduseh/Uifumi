mod client;
mod deeplink;
mod env;
mod sync_assets;
mod sync_content;
mod sync_preset;

pub use deeplink::{find_linked_workspace, parse_uifumi_uri, UimoriDeepLink};
pub use env::{env_or_winreg, resolve_uimori_token, resolve_uimori_url, DEFAULT_UIMORI_URL};
pub use sync_assets::{compute_workspace_asset_hashes, compute_workspace_asset_hashes_with_cache};

use crate::{
    workspace::{
        load_workspace_with_raw, output_filename, pack_risup, pack_to_spool, preview_pack,
        scan_assets, unpack_spool_to_dir, write_atomic, ArtifactKind, RawSidecar,
        WorkspaceDocument,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use client::{ensure_ok_status, parse_json_or_err, validate_path_segment, UimoriClient};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek},
    path::Path,
};
use sync_assets::AssetSnapshot;
use sync_content::sync_content_in_place;
use sync_preset::sync_preset_in_place;
use uuid::Uuid;

const NATIVE_WORK_FORMAT: &str = "native-work-v1";
const NATIVE_PERSONA_FORMAT: &str = "native-persona-v1";
const NATIVE_MODULE_FORMAT: &str = "native-module-v1";
const NATIVE_CREATIVE_PROGRAM_KIND: &str = "native-semantic";
const NATIVE_TRANSLATION_PROGRAM_KIND: &str = "native-translation-v1";

pub(super) fn native_content_format(v: &Value) -> Option<&str> {
    v.get("format")
        .and_then(Value::as_str)
        .filter(|f| matches!(*f, NATIVE_WORK_FORMAT | NATIVE_PERSONA_FORMAT | NATIVE_MODULE_FORMAT))
}

pub(super) fn is_native_content(v: &Value) -> bool {
    native_content_format(v).is_some()
}

pub(super) fn native_preset_program_kind(v: &Value) -> Option<&str> {
    v.get("programKind")
        .and_then(Value::as_str)
        .or_else(|| v.pointer("/program/kind").and_then(Value::as_str))
        .filter(|k| matches!(*k, NATIVE_CREATIVE_PROGRAM_KIND | NATIVE_TRANSLATION_PROGRAM_KIND))
}

pub(super) fn is_native_preset(v: &Value) -> bool {
    native_preset_program_kind(v).is_some()
}

pub(super) fn native_content_unsupported_error(target_id: &str, format: &str) -> UifumiError {
    let label = match format {
        NATIVE_PERSONA_FORMAT => "네이티브 페르소나",
        NATIVE_MODULE_FORMAT => "네이티브 모듈",
        _ => "네이티브 작품",
    };
    UifumiError::Format(format!(
        "Uimori {label}({target_id}, format={format})은 Risu .charx/.risum 아카이브가 아니므로 Uifumi에서 가져오거나 동기화할 수 없습니다. Uimori 스튜디오 또는 Uimori MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요."
    ))
}

pub(super) fn native_preset_unsupported_error(target_id: &str, program_kind: &str) -> UifumiError {
    let label = match program_kind {
        NATIVE_TRANSLATION_PROGRAM_KIND => "네이티브 번역 프리셋",
        _ => "네이티브 창작 프리셋",
    };
    UifumiError::Format(format!(
        "Uimori {label}({target_id}, programKind={program_kind})은 Risu .risup 프리셋이 아니므로 Uifumi에서 가져오거나 동기화할 수 없습니다. Uimori 스튜디오 또는 Uimori MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요."
    ))
}

fn response_error_code(resp: &client::HttpBytesResponse) -> Option<String> {
    serde_json::from_slice::<Value>(&resp.body)
        .ok()
        .and_then(|v| {
            v.get("code")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

fn check_native_pull_rejection(
    client: &mut UimoriClient,
    is_preset: bool,
    target_id: &str,
    resp: &client::HttpBytesResponse,
) -> Result<()> {
    let err_code = response_error_code(resp);
    if is_preset {
        // Probe resource metadata first so native-translation-v1 vs native-semantic is reported accurately
        // even when Uimori returns the shared 400 NATIVE_PRESET_RISUP_UNSUPPORTED code.
        if let Ok(meta_resp) =
            client.get_bytes(&format!("/api/resources/prompt-preset/{target_id}"))
        {
            if (200..300).contains(&meta_resp.status) {
                if let Ok(meta) = serde_json::from_slice::<Value>(&meta_resp.body) {
                    if let Some(kind) = native_preset_program_kind(&meta) {
                        return Err(native_preset_unsupported_error(target_id, kind));
                    }
                }
            }
        }
        if err_code.as_deref() == Some("NATIVE_PRESET_RISUP_UNSUPPORTED") {
            return Err(native_preset_unsupported_error(
                target_id,
                NATIVE_CREATIVE_PROGRAM_KIND,
            ));
        }
    } else {
        if let Ok(meta_resp) = client.get_bytes(&format!("/api/resources/content/{target_id}")) {
            if (200..300).contains(&meta_resp.status) {
                if let Ok(meta) = serde_json::from_slice::<Value>(&meta_resp.body) {
                    if let Some(fmt) = native_content_format(&meta) {
                        return Err(native_content_unsupported_error(target_id, fmt));
                    }
                }
            }
        }
        if matches!(
            err_code.as_deref(),
            Some("NATIVE_WORK_RISU_UNSUPPORTED" | "NATIVE_WORK_EXPORT_UNSUPPORTED")
        ) {
            return Err(native_content_unsupported_error(
                target_id,
                NATIVE_WORK_FORMAT,
            ));
        }
    }
    Ok(())
}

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
    pub create_new: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub force_rehash: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub keep_remote_assets: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub allow_empty_assets: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub content_kind: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable))]
    pub target_id: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional = nullable, type = "number | null"))]
    pub expected_revision: Option<i64>,
}

impl Default for UimoriPushRequest {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            access_token: None,
            create_chat: true,
            create_new: false,
            force_rehash: false,
            keep_remote_assets: false,
            allow_empty_assets: false,
            content_kind: None,
            target_id: None,
            expected_revision: None,
        }
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub content_kind: Option<String>,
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

// Keep sync bookkeeping out of the public link DTO. A missing flag on a
// pre-0.11 link falls back to the original card's onboarding presence.
#[derive(Serialize, Deserialize)]
struct LinkFile<T = UimoriLinkState> {
    #[serde(flatten)]
    link: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    had_local_onboarding: Option<bool>,
}

fn read_link(workspace_dir: &Path) -> Result<Option<LinkFile>> {
    let path = workspace_dir.join(".uifumi").join("uimori-link.json");
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            UifumiError::Format(format!("서재 연결 파일을 확인하세요 ({}): {e}", path.display()))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn get_uimori_link(workspace_dir: &Path) -> Option<UimoriLinkState> {
    read_link(workspace_dir)
        .ok()
        .flatten()
        .map(|file| file.link)
}

pub(super) fn resolve_sync_revision(
    target_id: &str,
    expected_revision: Option<i64>,
    existing: &Value,
) -> Result<i64> {
    if existing.get("id").and_then(Value::as_str) != Some(target_id) {
        return Err(UifumiError::Format("조회한 서재 항목 ID가 연결과 다릅니다.".into()));
    }
    let current = existing.get("revision").and_then(Value::as_i64).ok_or_else(|| {
        UifumiError::Format("서재 리비전을 확인할 수 없습니다.".into())
    })?;
    if let Some(expected) = expected_revision {
        if expected <= 0 {
            return Err(UifumiError::Format(format!(
                "유효하지 않은 expected_revision입니다 ({expected}): 1 이상의 정수여야 합니다."
            )));
        }
        if expected != current {
            return Err(UifumiError::Format(format!(
                "서재 편집 충돌 ({target_id}): 기대 리비전 r{expected}, 서재 r{current}."
            )));
        }
    }
    Ok(current)
}

pub fn save_uimori_link(workspace_dir: &Path, state: &UimoriLinkState) -> Result<()> {
    write_link(workspace_dir, state, None)
}

fn write_link(
    workspace_dir: &Path,
    state: &UimoriLinkState,
    had_local_onboarding: Option<bool>,
) -> Result<()> {
    let p = workspace_dir.join(".uifumi").join("uimori-link.json");
    let bytes = serde_json::to_vec_pretty(&LinkFile {
        link: state,
        had_local_onboarding,
    })?;
    write_atomic(&p, &bytes)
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
            if is_native_content(c) {
                continue;
            }
            let has_pkg = c
                .get("hasPackage")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !has_pkg {
                continue;
            }
            let id = c
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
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
            if is_native_preset(p)
                || p.get("programKind")
                    .and_then(|v| v.as_str())
                    .is_some_and(|k| k != "risu")
            {
                continue;
            }
            let id = p
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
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

fn detect_export_ext(
    resource_kind: &str,
    headers: &BTreeMap<String, String>,
    bytes: &[u8],
) -> &'static str {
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
    crate::workspace::require_empty_target(target_dir)?;
    validate_path_segment(&req.target_id, "Uimori 대상")?;
    let mut client = UimoriClient::new(&req.base_url)?;
    client.ensure_authenticated(req.access_token.as_deref())?;

    let auto_detect = req.resource_kind.trim().is_empty()
        || req.resource_kind.trim().eq_ignore_ascii_case("auto");
    let mut is_preset = req.resource_kind == "prompt-preset";
    let mut download = |path: &str| client.get_into(path, crate::archive_io::archive_spool());
    let mut resp = if is_preset {
        download(&format!(
            "/api/prompt-presets/{}/risu-export",
            req.target_id
        ))?
    } else {
        download(&format!("/api/content/{}/risu-export", req.target_id))?
    };
    if auto_detect && resp.status == 404 {
        let preset_resp = download(&format!(
            "/api/prompt-presets/{}/risu-export",
            req.target_id
        ))?;
        if preset_resp.status != 404 {
            is_preset = true;
            resp = preset_resp;
        }
    }
    let byte_size = resp.body.stream_position()?;
    resp.body.rewind()?;
    if !(200..300).contains(&resp.status) {
        let mut error = client::HttpBytesResponse {
            status: resp.status,
            headers: BTreeMap::new(),
            body: Vec::new(),
        };
        resp.body.read_to_end(&mut error.body)?;
        if matches!(error.status, 400 | 409) {
            check_native_pull_rejection(&mut client, is_preset, &req.target_id, &error)?;
        }
        ensure_ok_status(&error, "내보내기")?;
    }

    let revision = resp
        .headers
        .get("x-uimori-revision")
        .and_then(|s| s.trim().parse::<i64>().ok());
    let resolved_kind = if is_preset {
        "prompt-preset"
    } else {
        "content"
    };
    let mut magic = [0; 4];
    let len = byte_size.min(magic.len() as u64) as usize;
    resp.body.read_exact(&mut magic[..len])?;
    let ext = detect_export_ext(resolved_kind, &resp.headers, &magic[..len]);

    let summary = unpack_spool_to_dir(ext, &req.target_id, resp.body, target_dir)?;
    let pulled_content_kind = if !is_preset {
        resp.headers
            .get("x-uimori-content-kind")
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty())
    } else {
        None
    };
    let (asset_hashes, asset_stats) =
        sync_assets::checked_asset_hashes(target_dir, &scan_assets(target_dir)?, None, true)?;

    save_uimori_link(
        target_dir,
        &UimoriLinkState {
            base_url: client.base.clone(),
            resource_kind: if is_preset {
                "prompt-preset".into()
            } else {
                "content".into()
            },
            content_kind: pulled_content_kind,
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

struct LinkedWorkspace {
    link: UimoriLinkState,
    doc: WorkspaceDocument,
    raw: RawSidecar,
    had_local_onboarding: bool,
}

impl LinkFile {
    fn with_workspace(self, doc: WorkspaceDocument, raw: RawSidecar) -> LinkedWorkspace {
        let had_local_onboarding = self
            .had_local_onboarding
            .unwrap_or_else(|| raw.present_keys.contains("card.risuai.onboarding"));
        LinkedWorkspace {
            link: self.link,
            doc,
            raw,
            had_local_onboarding,
        }
    }
}

fn resolve_linked_workspace(
    workspace_dir: &Path,
    req: &UimoriPushRequest,
    create_new: bool,
    client_base: &str,
) -> Result<Option<LinkedWorkspace>> {
    let create_new = create_new || req.create_new;
    let explicit_target = req
        .target_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if req.keep_remote_assets && create_new {
        return Err(UifumiError::Format(
            "--keep-remote-assets는 --create-new와 함께 사용할 수 없습니다. 기존 연결된 서재 항목 갱신에서만 사용하세요.".into(),
        ));
    }
    if req.allow_empty_assets && create_new {
        return Err(UifumiError::Format(
            "--allow-empty-assets는 --create-new와 함께 사용할 수 없습니다. 기존 연결된 서재 항목 갱신에서만 사용하세요.".into(),
        ));
    }
    if req.keep_remote_assets && req.allow_empty_assets {
        return Err(UifumiError::Format(
            "--keep-remote-assets와 --allow-empty-assets는 함께 사용할 수 없습니다.".into(),
        ));
    }
    if explicit_target.is_some() && create_new {
        return Err(UifumiError::Format(
            "--target-id(target_id)는 기존 서재 항목 인플레이스 갱신 전용이므로 --create-new와 함께 사용할 수 없습니다.".into(),
        ));
    }
    if req.expected_revision.is_some() && create_new {
        return Err(UifumiError::Format(
            "--expected-revision(expected_revision)은 기존 서재 항목 인플레이스 갱신 전용이므로 --create-new와 함께 사용할 수 없습니다.".into(),
        ));
    }

    let stored_link = read_link(workspace_dir)?;
    if let Some(tid) = explicit_target {
        validate_path_segment(tid, "Uimori 대상")?;
        let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
        let rkind = if doc.kind == ArtifactKind::Risup {
            "prompt-preset"
        } else {
            "content"
        };
        let file = stored_link
            .filter(|file| {
                file.link.base_url.trim_end_matches('/') == client_base
                    && file.link.target_id == tid
                    && file.link.resource_kind == rkind
            })
            .unwrap_or_else(|| LinkFile {
                had_local_onboarding: Some(false),
                link: UimoriLinkState {
                    base_url: client_base.to_string(),
                    resource_kind: rkind.to_string(),
                    content_kind: None,
                    target_id: tid.to_string(),
                    title: doc.manifest.name.clone(),
                    last_revision: None,
                    asset_hashes: BTreeMap::new(),
                    asset_stats: BTreeMap::new(),
                },
            });
        return Ok(Some(file.with_workspace(doc, raw)));
    }

    let link = stored_link.filter(|_| !create_new);
    if req.keep_remote_assets && link.is_none() {
        return Err(UifumiError::Format(
            "--keep-remote-assets는 이미 연결된 서재 항목이 있거나 --target-id(target_id)를 지정했을 때만 사용할 수 있습니다.".into(),
        ));
    }
    if req.allow_empty_assets && link.is_none() {
        return Err(UifumiError::Format(
            "--allow-empty-assets는 이미 연결된 서재 항목이 있거나 --target-id(target_id)를 지정했을 때만 사용할 수 있습니다.".into(),
        ));
    }
    if req.expected_revision.is_some() && link.is_none() {
        return Err(UifumiError::Format(
            "연결된 서재 항목이 없어 expected_revision을 검사할 수 없습니다. 기존 항목에 연결하려면 target_id를 함께 지정하세요.".into(),
        ));
    }
    if let Some(file) = link {
        let link = &file.link;
        if link.base_url.trim_end_matches('/') != client_base {
            return Err(UifumiError::Format(
                "연결된 서재와 다른 서버입니다. 연결을 확인하거나 새 항목 등록 시 --create-new(또는 대상 ID 지정 시 --target-id)를 사용하세요.".into(),
            ));
        }
        validate_path_segment(&link.target_id, "Uimori 링크")?;
        let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
        return Ok(Some(file.with_workspace(doc, raw)));
    }
    Ok(None)
}

fn resolve_new_content_uimori_kind(
    kind: ArtifactKind,
    requested: Option<&str>,
    manifest_kind: Option<&str>,
) -> Result<&'static str> {
    let eff = requested
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| manifest_kind.map(str::trim).filter(|s| !s.is_empty()));
    match (kind, eff) {
        (ArtifactKind::Charx, None | Some("bot")) => Ok("bot"),
        (ArtifactKind::Charx, Some("persona")) => Ok("persona"),
        (ArtifactKind::Risum, None | Some("module")) => Ok("module"),
        (_, Some(other)) => Err(UifumiError::Format(format!(
            "아티팩트 종류({kind:?})와 호환되지 않는 Uimori 콘텐츠 종류입니다: '{other}'"
        ))),
        (ArtifactKind::Risup, _) => unreachable!(),
    }
}

pub fn preview_push_to_uimori(workspace_dir: &Path, req: &UimoriPushRequest) -> Result<Value> {
    let mut client = UimoriClient::new(&req.base_url)?;
    if let Some(linked) = resolve_linked_workspace(workspace_dir, req, false, &client.base)? {
        let LinkedWorkspace { link, doc, .. } = &linked;
        client.ensure_authenticated(req.access_token.as_deref())?;

        let remote_path = format!("/api/resources/{}/{}", link.resource_kind, link.target_id);
        let get_resp = client.get_bytes(&remote_path)?;
        let existing = parse_json_or_err(&get_resp, "서재 항목 사전 점검")?;
        if link.resource_kind == "prompt-preset" {
            let current_rev =
                sync_preset::check_preset_target(link, &existing, req.expected_revision)?;
            return Ok(json!({
                "dry_run": true,
                "mode": "in_place",
                "artifact_kind": doc.kind,
                "resource_kind": link.resource_kind,
                "target_id": link.target_id,
                "title": doc.manifest.name,
                "remote_revision": current_rev
            }));
        }

        let (current_rev, _) = sync_content::check_content_target(&linked, &existing, req)?;
        let remote_asset_count =
            sync_content::checked_remote_asset_count(&existing["package"], &linked, req)?;
        let changed_assets = sync_assets::preview_change_count(workspace_dir, &linked, req)?;
        return Ok(json!({
            "dry_run": true,
            "mode": "in_place",
            "artifact_kind": doc.kind,
            "resource_kind": link.resource_kind,
            "target_id": link.target_id,
            "title": doc.manifest.name,
            "remote_revision": current_rev,
            "local_asset_count": doc.assets.len(),
            "remote_asset_count": remote_asset_count,
            "changed_asset_count": changed_assets,
            "keep_remote_assets": req.keep_remote_assets,
            "allow_empty_assets": req.allow_empty_assets
        }));
    }

    let prev_link_kind = get_uimori_link(workspace_dir).and_then(|l| l.content_kind);
    let (summary, byte_size) = preview_pack(workspace_dir)?;
    let kind = summary.kind;
    let content_kind = match kind {
        ArtifactKind::Charx | ArtifactKind::Risum => Some(resolve_new_content_uimori_kind(
            kind,
            req.content_kind.as_deref(),
            prev_link_kind.as_deref(),
        )?),
        ArtifactKind::Risup => None,
    };
    Ok(json!({
        "dry_run": true,
        "mode": "create_new",
        "base_url": client.base,
        "artifact_kind": kind,
        "content_kind": content_kind,
        "title": summary.name,
        "byte_size": byte_size,
        "create_chat": req.create_chat && content_kind == Some("bot")
    }))
}

pub fn push_to_uimori(workspace_dir: &Path, req: &UimoriPushRequest) -> Result<UimoriPushResult> {
    push_workspace(workspace_dir, req, req.create_new)
}

pub fn push_to_uimori_as_new(workspace_dir: &Path, req: &UimoriPushRequest) -> Result<UimoriPushResult> {
    push_workspace(workspace_dir, req, true)
}

fn push_workspace(workspace_dir: &Path, req: &UimoriPushRequest, create_new: bool) -> Result<UimoriPushResult> {
    let mut client = UimoriClient::new(&req.base_url)?;
    let linked = resolve_linked_workspace(workspace_dir, req, create_new, &client.base)?;
    client.ensure_authenticated(req.access_token.as_deref())?;
    if let Some(linked) = linked {
        let assets = AssetSnapshot::for_push(workspace_dir, &linked, req)?;
        let result = match linked.doc.kind {
            ArtifactKind::Risup => sync_preset_in_place(
                &mut client,
                workspace_dir,
                &linked,
                assets,
                req.expected_revision,
            ),
            ArtifactKind::Charx | ArtifactKind::Risum => {
                sync_content_in_place(&mut client, workspace_dir, &linked, assets, req)
            }
        }?;
        return result
            .ok_or_else(|| UifumiError::Format(format!(
                "연결된 서재 항목({})을 갱신할 수 없습니다. 대상과 형식, 에셋을 확인하세요. 별도 항목 등록은 --create-new를 사용하세요.",
                linked.link.target_id
            )));
    }

    let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
    let (asset_hashes, asset_stats) =
        sync_assets::checked_asset_hashes(workspace_dir, &doc.assets, None, req.force_rehash)?;
    let prev_link_kind = get_uimori_link(workspace_dir).and_then(|l| l.content_kind);
    let file_name = output_filename(&doc);
    let kind = doc.kind;

    match kind {
        ArtifactKind::Charx | ArtifactKind::Risum => {
            let uimori_kind = resolve_new_content_uimori_kind(
                kind,
                req.content_kind.as_deref(),
                prev_link_kind.as_deref(),
            )?;

            let (archive, byte_size) = pack_to_spool(workspace_dir, &doc, &raw)?;
            // Both send bodies have a known length. Keep Content-Length on the
            // wire even for a large archive backed by a temporary file.
            let upload_resp = match archive.into_inner() {
                tempfile::SpooledData::InMemory(bytes) => client.post_bytes(
                    "/api/uploads",
                    "application/octet-stream",
                    bytes.into_inner(),
                )?,
                tempfile::SpooledData::OnDisk(file) => {
                    client.post_bytes("/api/uploads", "application/octet-stream", file)?
                }
            };
            let upload_json = parse_json_or_err(&upload_resp, "파일 업로드")?;
            let upload_id = upload_json
                .get("uploadId")
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    UifumiError::Format("Uimori 업로드 응답에 uploadId가 없습니다.".into())
                })?;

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

            let create_chat = req.create_chat && uimori_kind == "bot";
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

            if target_id.is_empty() {
                return Err(UifumiError::Format("등록 응답에 대상 ID가 없습니다. 재시도 전 서재를 확인하세요.".into()));
            }
            write_link(
                    workspace_dir,
                    &UimoriLinkState {
                        base_url: client.base.clone(),
                        resource_kind: "content".into(),
                        content_kind: Some(uimori_kind.to_string()),
                        target_id: target_id.clone(),
                        title: title.clone(),
                        last_revision: Some(1),
                        asset_hashes,
                        asset_stats,
                    },
                    (kind == ArtifactKind::Charx).then_some(doc.onboarding.is_some()),
                ).map_err(|e| UifumiError::Format(format!(
                    "서재 등록 완료({target_id}), 연결 파일 저장 실패. 재등록 전 연결을 복구하세요: {e}"
                )))?;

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
            let bytes = pack_risup(&doc, &raw)?;
            let byte_size = bytes.len() as u64;
            let source_obj = json!({
                "name": file_name,
                "base64": B64.encode(bytes),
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

            if target_id.is_empty() {
                return Err(UifumiError::Format("등록 응답에 대상 ID가 없습니다. 재시도 전 서재를 확인하세요.".into()));
            }
            save_uimori_link(
                    workspace_dir,
                    &UimoriLinkState {
                        base_url: client.base.clone(),
                        resource_kind: "prompt-preset".into(),
                        content_kind: None,
                        target_id: target_id.clone(),
                        title: title.clone(),
                        last_revision: rev,
                        asset_hashes,
                        asset_stats,
                    },
                ).map_err(|e| UifumiError::Format(format!(
                    "서재 등록 완료({target_id}), 연결 파일 저장 실패. 재등록 전 연결을 복구하세요: {e}"
                )))?;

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
mod tests;
