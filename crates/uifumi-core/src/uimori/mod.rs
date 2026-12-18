mod client;
mod deeplink;
mod env;
mod sync_content;
mod sync_preset;

pub use deeplink::{find_linked_workspace, parse_uifumi_uri, UimoriDeepLink};
pub use env::{env_or_winreg, resolve_uimori_token, resolve_uimori_url, DEFAULT_UIMORI_URL};
pub use sync_content::{compute_workspace_asset_hashes, compute_workspace_asset_hashes_with_cache};

use crate::{
    workspace::{
        load_workspace, pack_to_bytes, unpack_bytes_to_dir, write_atomic,
        ArtifactKind,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use client::{ensure_ok_status, parse_json_or_err, validate_path_segment, UimoriClient};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
use sync_content::sync_content_in_place;
use sync_preset::sync_preset_in_place;
use uuid::Uuid;

const MAX_UIMORI_IMAGE_BYTES: usize = 90 * 1024 * 1024;
const NATIVE_WORK_FORMAT: &str = "native-work-v1";
const NATIVE_CREATIVE_PROGRAM_KIND: &str = "native-semantic";

pub(super) fn is_native_work_content(v: &Value) -> bool {
    v.get("format")
        .and_then(Value::as_str)
        .is_some_and(|f| f == NATIVE_WORK_FORMAT)
}

pub(super) fn is_native_creative_preset(v: &Value) -> bool {
    v.get("programKind")
        .and_then(Value::as_str)
        .is_some_and(|k| k == NATIVE_CREATIVE_PROGRAM_KIND)
        || v.pointer("/program/kind")
            .and_then(Value::as_str)
            .is_some_and(|k| k == NATIVE_CREATIVE_PROGRAM_KIND)
}

pub(super) fn native_work_unsupported_error(target_id: &str) -> UifumiError {
    UifumiError::Format(format!(
        "Uimori 네이티브 작품({target_id}, format={NATIVE_WORK_FORMAT})은 Risu .charx/.risum 아카이브가 아니므로 Uifumi에서 가져오거나 동기화할 수 없습니다. Uimori 스튜디오 또는 Uimori MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요."
    ))
}

pub(super) fn native_preset_unsupported_error(target_id: &str) -> UifumiError {
    UifumiError::Format(format!(
        "Uimori 네이티브 창작 프리셋({target_id}, programKind={NATIVE_CREATIVE_PROGRAM_KIND})은 Risu .risup 프리셋이 아니므로 Uifumi에서 가져오거나 동기화할 수 없습니다. Uimori 스튜디오 또는 Uimori MCP(resource_read / resource_patch / resource_save)에서 편집해 주세요."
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
        if err_code.as_deref() == Some("NATIVE_PRESET_RISUP_UNSUPPORTED") {
            return Err(native_preset_unsupported_error(target_id));
        }
        if let Ok(meta_resp) =
            client.get_bytes(&format!("/api/resources/prompt-preset/{target_id}"))
        {
            if (200..300).contains(&meta_resp.status) {
                if let Ok(meta) = serde_json::from_slice::<Value>(&meta_resp.body) {
                    if is_native_creative_preset(&meta) {
                        return Err(native_preset_unsupported_error(target_id));
                    }
                }
            }
        }
    } else {
        if matches!(
            err_code.as_deref(),
            Some("NATIVE_WORK_RISU_UNSUPPORTED" | "NATIVE_WORK_EXPORT_UNSUPPORTED")
        ) {
            return Err(native_work_unsupported_error(target_id));
        }
        if let Ok(meta_resp) = client.get_bytes(&format!("/api/resources/content/{target_id}")) {
            if (200..300).contains(&meta_resp.status) {
                if let Ok(meta) = serde_json::from_slice::<Value>(&meta_resp.body) {
                    if is_native_work_content(&meta) {
                        return Err(native_work_unsupported_error(target_id));
                    }
                }
            }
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

fn read_link(workspace_dir: &Path) -> Result<Option<UimoriLinkState>> {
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
    read_link(workspace_dir).ok().flatten()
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
    let p = workspace_dir.join(".uifumi").join("uimori-link.json");
    let bytes = serde_json::to_vec_pretty(state)?;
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
            if is_native_work_content(c) {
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
            if is_native_creative_preset(p)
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
    let mut resp = if is_preset {
        client.get_bytes(&format!("/api/prompt-presets/{}/risu-export", req.target_id))?
    } else {
        client.get_bytes(&format!("/api/content/{}/risu-export", req.target_id))?
    };
    if auto_detect && resp.status == 404 {
        let preset_resp =
            client.get_bytes(&format!("/api/prompt-presets/{}/risu-export", req.target_id))?;
        if preset_resp.status != 404 {
            is_preset = true;
            resp = preset_resp;
        }
    }
    if resp.status == 400 || resp.status == 409 {
        check_native_pull_rejection(&mut client, is_preset, &req.target_id, &resp)?;
    }
    ensure_ok_status(&resp, "내보내기")?;

    let revision = resp
        .headers
        .get("x-uimori-revision")
        .and_then(|s| s.trim().parse::<i64>().ok());
    let resolved_kind = if is_preset { "prompt-preset" } else { "content" };
    let ext = detect_export_ext(resolved_kind, &resp.headers, &resp.body);
    let byte_size = resp.body.len() as u64;

    let summary = unpack_bytes_to_dir(ext, &req.target_id, &resp.body, target_dir)?;
    if !is_preset
        && summary.kind == ArtifactKind::Charx
        && resp
            .headers
            .get("x-uimori-content-kind")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("persona"))
    {
        let mut pulled_doc = load_workspace(target_dir)?;
        pulled_doc.manifest.uimori_kind = Some("persona".into());
        crate::workspace::save_workspace(target_dir, &pulled_doc)?;
    }
    let (asset_hashes, asset_stats) =
        sync_content::checked_asset_hashes(target_dir, None, true)?;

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

#[allow(clippy::too_many_arguments)]
fn try_in_place_sync(
    client: &mut UimoriClient,
    workspace_dir: &Path,
    link: &UimoriLinkState,
    current_hashes: &BTreeMap<String, String>,
    current_stats: &BTreeMap<String, AssetStatEntry>,
    keep_remote_assets: bool,
    allow_empty_assets: bool,
    expected_revision: Option<i64>,
) -> Result<Option<UimoriPushResult>> {
    validate_path_segment(&link.target_id, "Uimori 링크")?;
    let doc = load_workspace(workspace_dir)?;
    let raw = crate::workspace::load_raw_sidecar(workspace_dir)?;

    match doc.kind {
        ArtifactKind::Risup => sync_preset_in_place(
            client,
            workspace_dir,
            &doc,
            &raw,
            link,
            current_hashes,
            current_stats,
            expected_revision,
        ),
        ArtifactKind::Charx | ArtifactKind::Risum => sync_content_in_place(
            client,
            workspace_dir,
            &doc,
            &raw,
            link,
            current_hashes,
            current_stats,
            keep_remote_assets,
            allow_empty_assets,
            expected_revision,
        ),
    }
}

fn resolve_effective_push_link(
    workspace_dir: &Path,
    req: &UimoriPushRequest,
    create_new: bool,
    client_base: &str,
) -> Result<Option<UimoriLinkState>> {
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
        let doc = load_workspace(workspace_dir)?;
        let rkind = if doc.kind == ArtifactKind::Risup {
            "prompt-preset"
        } else {
            "content"
        };
        if let Some(existing) = stored_link.filter(|l| {
            l.base_url.trim_end_matches('/') == client_base
                && l.target_id == tid
                && l.resource_kind == rkind
        }) {
            return Ok(Some(existing));
        }
        return Ok(Some(UimoriLinkState {
            base_url: client_base.to_string(),
            resource_kind: rkind.to_string(),
            target_id: tid.to_string(),
            title: doc.manifest.name,
            last_revision: None,
            asset_hashes: BTreeMap::new(),
            asset_stats: BTreeMap::new(),
        }));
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
    if let Some(link) = &link {
        if link.base_url.trim_end_matches('/') != client_base {
            return Err(UifumiError::Format(
                "연결된 서재와 다른 서버입니다. 연결을 확인하거나 새 항목 등록 시 --create-new(또는 대상 ID 지정 시 --target-id)를 사용하세요.".into(),
            ));
        }
    }
    Ok(link)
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
    let link = resolve_effective_push_link(workspace_dir, req, false, &client.base)?;
    if let Some(link) = &link {
        validate_path_segment(&link.target_id, "Uimori 링크")?;
        let doc = load_workspace(workspace_dir)?;
        client.ensure_authenticated(req.access_token.as_deref())?;
        let (asset_hashes, _) = if req.keep_remote_assets {
            (link.asset_hashes.clone(), link.asset_stats.clone())
        } else {
            sync_content::checked_asset_hashes(
                workspace_dir,
                Some(&link.asset_stats),
                req.force_rehash,
            )?
        };

        let remote_path = format!("/api/resources/{}/{}", link.resource_kind, link.target_id);
        let get_resp = client.get_bytes(&remote_path)?;
        let existing = parse_json_or_err(&get_resp, "서재 항목 사전 점검")?;
        if link.resource_kind == "prompt-preset" {
            if is_native_creative_preset(&existing) {
                return Err(native_preset_unsupported_error(&link.target_id));
            }
            let current_rev =
                resolve_sync_revision(&link.target_id, req.expected_revision, &existing)?;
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

        if is_native_work_content(&existing) {
            return Err(native_work_unsupported_error(&link.target_id));
        }
        let current_rev =
            resolve_sync_revision(&link.target_id, req.expected_revision, &existing)?;
        let pkg = existing.get("package").cloned().unwrap_or_else(|| json!({}));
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
        if !req.keep_remote_assets
            && !req.allow_empty_assets
            && doc.assets.is_empty()
            && remote_asset_count > 0
        {
            return Err(UifumiError::Format(format!(
                "로컬 assets/ 폴더가 비어 있는데 원격 서재 항목({})에 에셋 {}개가 있습니다. 원격 에셋을 유지하려면 --keep-remote-assets(keep_remote_assets: true), 원격 에셋을 모두 비우려면 --allow-empty-assets(allow_empty_assets: true)를 사용하세요.",
                link.target_id, remote_asset_count
            )));
        }
        let changed_assets = if req.keep_remote_assets {
            0usize
        } else {
            doc.assets
                .iter()
                .filter(|a| link.asset_hashes.get(&a.path) != asset_hashes.get(&a.path))
                .count()
        };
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

    let doc = load_workspace(workspace_dir)?;
    let (_, kind, bytes) = pack_to_bytes(workspace_dir)?;
    let content_kind = match kind {
        ArtifactKind::Charx | ArtifactKind::Risum => Some(resolve_new_content_uimori_kind(
            kind,
            req.content_kind.as_deref(),
            doc.manifest.uimori_kind.as_deref(),
        )?),
        ArtifactKind::Risup => None,
    };
    Ok(json!({
        "dry_run": true,
        "mode": "create_new",
        "base_url": client.base,
        "artifact_kind": kind,
        "content_kind": content_kind,
        "title": doc.manifest.name,
        "byte_size": bytes.len(),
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
    let link = resolve_effective_push_link(workspace_dir, req, create_new, &client.base)?;
    client.ensure_authenticated(req.access_token.as_deref())?;
    let (asset_hashes, asset_stats) = if req.keep_remote_assets {
        let linked = link.as_ref().unwrap();
        (linked.asset_hashes.clone(), linked.asset_stats.clone())
    } else {
        sync_content::checked_asset_hashes(
            workspace_dir,
            link.as_ref().map(|l| &l.asset_stats),
            req.force_rehash,
        )?
    };

    if let Some(link) = &link {
        return try_in_place_sync(
            &mut client,
            workspace_dir,
            link,
            &asset_hashes,
            &asset_stats,
            req.keep_remote_assets,
            req.allow_empty_assets,
            req.expected_revision,
        )?
        .ok_or_else(|| UifumiError::Format(format!(
            "연결된 서재 항목({})을 갱신할 수 없습니다. 대상과 형식, 에셋을 확인하세요. 별도 항목 등록은 --create-new를 사용하세요.",
            link.target_id
        )));
    }

    let manifest_uimori_kind = load_workspace(workspace_dir)?.manifest.uimori_kind;
    let (file_name, kind, bytes) = pack_to_bytes(workspace_dir)?;
    let byte_size = bytes.len() as u64;

    match kind {
        ArtifactKind::Charx | ArtifactKind::Risum => {
            let uimori_kind = resolve_new_content_uimori_kind(
                kind,
                req.content_kind.as_deref(),
                manifest_uimori_kind.as_deref(),
            )?;

            let upload_resp =
                client.post_bytes("/api/uploads", "application/octet-stream", &bytes)?;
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
            save_uimori_link(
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

            if target_id.is_empty() {
                return Err(UifumiError::Format("등록 응답에 대상 ID가 없습니다. 재시도 전 서재를 확인하세요.".into()));
            }
            save_uimori_link(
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
mod tests {
    use super::sync_preset::reconcile_risup_values;
    use super::*;
    use crate::workspace::{init_workspace, save_workspace};
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    use std::thread;
    use std::time::Duration;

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
            let mut logout_count = 0usize;
            for _ in 0..11 {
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
                    ("DELETE", "/api/session") => {
                        let has_session_cookie = req.headers().iter().any(|h| {
                            h.field.equiv("Cookie")
                                && h.value.as_str().contains("uimori_session=abc123")
                        });
                        assert!(has_session_cookie, "Session cookie missing on logout");
                        logout_count += 1;
                        tiny_http::Response::from_string(
                            r#"{"required":true,"authenticated":false}"#,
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
            logout_count
        });

        let first = push_to_uimori(
            dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: Some("secret-test-token".into()),
                create_chat: true,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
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
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(handle.join().unwrap(), 2);

        assert!(second.synced_in_place);
        assert_eq!(second.target_id, "bot_123");
        assert_eq!(second.revision, Some(2));
    }

    #[test]
    fn revokes_session_on_drop_even_when_request_fails_and_retries_transient_logout_error() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");
        let expected_origin = base_url.clone();

        let handle = thread::spawn(move || {
            let mut delete_attempts = 0usize;
            for _ in 0..5 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock uimori error-logout server timed out");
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
                    ("POST", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":true,"authenticated":true}"#,
                    )
                    .with_header(
                        tiny_http::Header::from_bytes(
                            &b"Set-Cookie"[..],
                            &b"uimori_session=errtok999; Path=/; HttpOnly"[..],
                        )
                        .unwrap(),
                    ),
                    ("GET", "/api/library?view=summary") => {
                        tiny_http::Response::from_string(r#"{"message":"boom"}"#)
                            .with_status_code(500)
                    }
                    ("DELETE", "/api/session") => {
                        let has_cookie = req.headers().iter().any(|h| {
                            h.field.equiv("Cookie")
                                && h.value.as_str().contains("uimori_session=errtok999")
                        });
                        assert!(has_cookie, "Session cookie missing on error-path logout");
                        delete_attempts += 1;
                        if delete_attempts == 1 {
                            tiny_http::Response::from_string(r#"{"message":"busy"}"#)
                                .with_status_code(503)
                        } else {
                            tiny_http::Response::from_string(
                                r#"{"required":true,"authenticated":false}"#,
                            )
                        }
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
            delete_attempts
        });

        let err = list_uimori_library(&base_url, Some("secret-test-token"))
            .expect_err("500 library response should fail");
        assert!(err.to_string().contains("500"));
        assert_eq!(handle.join().unwrap(), 2);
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
                    "/api/content/bot_9/risu-export" => {
                        tiny_http::Response::from_data(charx_bytes.clone())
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
                            )
                    }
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
        let mut raw = crate::workspace::load_raw_sidecar(dir).unwrap();
        raw.card = Some(json!({"data": {"assets": [
            {"uri": "embeded://assets/other/smile.png", "name": "happy", "ext": "png"},
            {"uri": "embedded://assets/other/smile.png", "name": "cheer", "ext": "png"}
        ]}}));
        crate::workspace::write_raw_sidecar(dir, &raw).unwrap();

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
                        let decoded = B64.decode(parsed["base64"].as_str().unwrap()).unwrap();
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
                        let native = &stored_pkg["nativeRisu"];
                        let images = native["assets"].as_array().unwrap();
                        if rev == 1 {
                            assert_eq!(images.len(), 3);
                            assert_eq!(images[1]["name"], "happy");
                            assert_eq!(images[2]["name"], "cheer");
                            assert_eq!(images[1]["imageId"], images[2]["imageId"]);
                            assert_eq!(native["card"]["assets"][2]["name"], "cheer");
                        } else {
                            assert_eq!(images.len(), 1);
                            assert_eq!(native["card"]["assets"].as_array().unwrap().len(), 1);
                        }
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
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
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
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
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

        assert!(
            parse_uifumi_uri("http://open?url=http://127.0.0.1:4310&kind=content&id=a").is_none()
        );
        assert!(
            parse_uifumi_uri("uifumi://open?url=http://127.0.0.1:4310&kind=evil&id=a").is_none()
        );
        assert!(
            parse_uifumi_uri("uifumi://open?url=http://127.0.0.1:4310&kind=content&id=../bad")
                .is_none()
        );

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
                    ("POST", "/api/resources/save") => {
                        tiny_http::Response::from_string(r#"{"message":"validation failed"}"#)
                            .with_status_code(400)
                    }
                    other => {
                        panic!("Unexpected fallback request (should not duplicate!): {other:?}")
                    }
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
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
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

    #[test]
    fn pushes_persona_charx_and_preserves_unmanaged_server_extensions_on_module_and_persona() {
        let stage = tempfile::tempdir().unwrap();
        let persona_dir = stage.path().join("persona_ws");
        init_workspace(&persona_dir, ArtifactKind::Charx, "Seo Yuhan").unwrap();
        let mut pdoc = load_workspace(&persona_dir).unwrap();
        pdoc.manifest.uimori_kind = Some("persona".into());
        pdoc.translation_guide = Some(json!({
            "instructions": "존댓말 유지",
            "terms": [{ "source": "Yuhan", "target": "유한" }]
        }));
        save_workspace(&persona_dir, &pdoc).unwrap();

        let mod_dir = stage.path().join("mod_ws");
        init_workspace(&mod_dir, ArtifactKind::Risum, "CompanionMod").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        save_uimori_link(
            &mod_dir,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "mod_99".into(),
                title: "CompanionMod".into(),
                last_revision: Some(1),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let handle = thread::spawn(move || {
            for _ in 0..7 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock server timed out");
                let url = req.url().to_string();
                let mut body_bytes = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body_bytes);

                let resp = match (req.method().as_str(), url.as_str()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("POST", "/api/uploads") => tiny_http::Response::from_string(
                        r#"{"uploadId":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","bytes":100,"sha256":"abc"}"#,
                    ),
                    ("POST", "/api/risu-imports/prepare") => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["kind"], "persona");
                        tiny_http::Response::from_string(
                            r#"{"preparedId":"p_1","digest":"deadbeef","title":"Seo Yuhan"}"#,
                        )
                    }
                    ("POST", "/api/risu-imports/apply") => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["kind"], "persona");
                        assert_eq!(parsed["createChat"], false);
                        tiny_http::Response::from_string(
                            r#"{"receipt":{"id":"rcpt_p","created":true,"items":[{"key":"persona","id":"per_1"}]}}"#,
                        )
                    }
                    ("GET", "/api/resources/content/mod_99") => tiny_http::Response::from_string(
                        r#"{"id":"mod_99","revision":1,"kind":"module","title":"CompanionMod","description":"","text":"","loading":"discoverable","relatedIds":[],"package":{"version":2,"nativeRisu":{"version":1,"card":{},"module":{"name":"CompanionMod","assets":[],"extensions":{"uimori":{"translationGuide":{"instructions":"서버 전용 가이드","terms":[]}}}},"assets":[],"sourceHash":"old"}}}"#,
                    ),
                    ("POST", "/api/resources/save") => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["model"]["kind"], "module");
                        assert_eq!(
                            parsed.pointer("/model/package/nativeRisu/module/extensions/uimori/translationGuide/instructions"),
                            Some(&json!("서버 전용 가이드")),
                            "unmanaged server translationGuide must be preserved on in-place module sync"
                        );
                        tiny_http::Response::from_string(
                            r#"{"saved":{"id":"mod_99","revision":2},"created":false}"#,
                        )
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
        });

        let persona_res = push_to_uimori(
            &persona_dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: true,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(persona_res.target_id, "per_1");

        let mod_res = push_to_uimori(
            &mod_dir,
            &UimoriPushRequest {
                base_url,
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap();
        handle.join().unwrap();
        assert!(mod_res.synced_in_place);
        assert_eq!(mod_res.revision, Some(2));
    }

    #[test]
    fn in_place_sync_reconciles_server_profile_refs_preserves_null_module_and_pull_records_persona_kind(
    ) {
        let stage = tempfile::tempdir().unwrap();
        let ws_dir = stage.path().join("persona_sync");
        init_workspace(&ws_dir, ArtifactKind::Charx, "Seo Yuhan").unwrap();
        let mut doc = load_workspace(&ws_dir).unwrap();
        doc.illustration_profiles = Some(vec![json!({
            "id": "seo-yuhan",
            "name": "Seo Yuhan",
            "appearance": "updated appearance",
            "outfits": [{ "id": "suit", "label": "Suit", "prompt": "tailored suit" }]
        })]);
        save_workspace(&ws_dir, &doc).unwrap();

        let pulled_dir = stage.path().join("pulled_persona");
        let (_, _, charx_bytes) = pack_to_bytes(&ws_dir).unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        save_uimori_link(
            &ws_dir,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "persona_7".into(),
                title: "Seo Yuhan".into(),
                last_revision: Some(2),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let handle = thread::spawn(move || {
            for _ in 0..5 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock server timed out");
                let url = req.url().to_string();
                let mut body_bytes = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body_bytes);

                let resp = match (req.method().as_str(), url.as_str()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("GET", "/api/resources/content/persona_7") => {
                        tiny_http::Response::from_string(
                            r#"{"id":"persona_7","revision":2,"kind":"persona","title":"Seo Yuhan","description":"","text":"","loading":"pinned","relatedIds":[],"package":{"version":2,"nativeRisu":{"version":1,"card":{"name":"Seo Yuhan","extensions":{"uimori":{"illustrationProfiles":[{"id":"seo-yuhan","name":"Seo Yuhan","appearance":"old","referenceImageId":"srv-img-1","referenceCrop":{"x":0.1,"y":0.2,"w":0.5,"h":0.5},"outfits":[{"id":"suit","label":"Suit","prompt":"old","referenceImageId":"srv-outfit-1","referenceCrop":{"x":0.0,"y":0.0,"w":1.0,"h":1.0}}]}]}}},"module":null,"assets":[],"sourceHash":"old"}}}"#,
                        )
                    }
                    ("POST", "/api/resources/save") => {
                        let parsed: Value = serde_json::from_slice(&body_bytes).unwrap();
                        assert_eq!(parsed["model"]["kind"], "persona");
                        assert_eq!(
                            parsed.pointer("/model/package/nativeRisu/module"),
                            Some(&Value::Null),
                            "pure-card persona must keep nativeRisu.module as null"
                        );
                        let prof = parsed
                            .pointer("/model/package/nativeRisu/card/extensions/uimori/illustrationProfiles/0")
                            .expect("reconciled profile");
                        assert_eq!(prof["appearance"], "updated appearance");
                        assert_eq!(prof["referenceImageId"], "srv-img-1");
                        assert_eq!(prof["referenceCrop"]["x"], 0.1);
                        assert_eq!(prof["outfits"][0]["referenceImageId"], "srv-outfit-1");
                        assert_eq!(prof["outfits"][0]["referenceCrop"]["w"], 1.0);
                        tiny_http::Response::from_string(
                            r#"{"saved":{"id":"persona_7","revision":3},"created":false}"#,
                        )
                    }
                    ("GET", "/api/content/persona_7/risu-export") => {
                        tiny_http::Response::from_data(charx_bytes.clone())
                            .with_header(
                                tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"3"[..])
                                    .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"X-Uimori-Content-Kind"[..],
                                    &b"persona"[..],
                                )
                                .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Disposition"[..],
                                    &b"attachment; filename=\"uimori.charx\""[..],
                                )
                                .unwrap(),
                            )
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
        });

        let sync_res = push_to_uimori(
            &ws_dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(sync_res.synced_in_place);
        assert_eq!(sync_res.revision, Some(3));

        pull_from_uimori(
            &UimoriPullRequest {
                base_url,
                access_token: None,
                resource_kind: "content".into(),
                target_id: "persona_7".into(),
            },
            &pulled_dir,
        )
        .unwrap();
        handle.join().unwrap();

        let pulled_doc = load_workspace(&pulled_dir).unwrap();
        assert_eq!(pulled_doc.manifest.uimori_kind.as_deref(), Some("persona"));
    }

    #[test]
    fn keep_remote_assets_preserves_server_images_and_blocks_accidental_empty_wipe() {
        let stage = tempfile::tempdir().unwrap();
        let bot_dir = stage.path().join("bot_ws");
        init_workspace(&bot_dir, ArtifactKind::Charx, "NoLocalAssetsBot").unwrap();
        let mut doc = load_workspace(&bot_dir).unwrap();
        doc.first_message = "Patched on Linux without assets!".into();
        save_workspace(&bot_dir, &doc).unwrap();

        let mod_dir = stage.path().join("mod_ws");
        init_workspace(&mod_dir, ArtifactKind::Risum, "NoLocalAssetsMod").unwrap();
        let mut mdoc = load_workspace(&mod_dir).unwrap();
        mdoc.description = "Updated module text!".into();
        save_workspace(&mod_dir, &mdoc).unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        let prior_hashes = BTreeMap::from([(
            "assets/icon/main.webp".to_string(),
            "deadbeef".repeat(8),
        )]);
        save_uimori_link(
            &bot_dir,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "bot_keep_1".into(),
                title: "NoLocalAssetsBot".into(),
                last_revision: Some(4),
                asset_hashes: prior_hashes.clone(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();
        save_uimori_link(
            &mod_dir,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "mod_keep_1".into(),
                title: "NoLocalAssetsMod".into(),
                last_revision: Some(2),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let remote_hash = "a".repeat(64);
        let remote_hash_c = remote_hash.clone();
        let handle = thread::spawn(move || {
            let bot_remote = json!({
                "id": "bot_keep_1",
                "revision": 4,
                "kind": "bot",
                "title": "NoLocalAssetsBot",
                "description": "",
                "text": "",
                "loading": "discoverable",
                "relatedIds": [],
                "package": {
                    "version": 2,
                    "images": [{
                        "id": "image-0",
                        "title": "main",
                        "description": "",
                        "blobHash": remote_hash_c,
                        "mime": "image/webp",
                        "allowedUse": "profile"
                    }],
                    "portraitImageId": "image-0",
                    "nativeRisu": {
                        "version": 1,
                        "card": {
                            "name": "NoLocalAssetsBot",
                            "assets": [{
                                "type": "icon",
                                "uri": "embeded://assets/icon/main.webp",
                                "name": "main",
                                "ext": "webp"
                            }]
                        },
                        "module": { "assets": [["bgm", "embeded://__risu_module__/0.webp", "webp"]] },
                        "assets": [{
                            "name": "main",
                            "uri": "embeded://assets/icon/main.webp",
                            "imageId": "image-0"
                        }],
                        "sourceHash": "0".repeat(64)
                    }
                }
            });
            let mod_remote = json!({
                "id": "mod_keep_1",
                "revision": 2,
                "kind": "module",
                "title": "NoLocalAssetsMod",
                "description": "",
                "text": "",
                "loading": "discoverable",
                "relatedIds": [],
                "package": {
                    "version": 2,
                    "images": [{
                        "id": "image-0",
                        "title": "badge",
                        "description": "",
                        "blobHash": remote_hash_c,
                        "mime": "image/webp",
                        "allowedUse": "both"
                    }],
                    "nativeRisu": {
                        "version": 1,
                        "card": {},
                        "module": {
                            "name": "NoLocalAssetsMod",
                            "assets": [["badge", "embeded://module-assets/image-0.webp", "webp"]]
                        },
                        "assets": [{
                            "name": "badge",
                            "uri": "embeded://module-assets/image-0.webp",
                            "imageId": "image-0"
                        }],
                        "sourceHash": "0".repeat(64)
                    }
                }
            });

            // 1) Guarded push without keep_remote_assets: session + get content (2 reqs)
            // 2) Charx push with keep_remote_assets: session + get content + save (3 reqs)
            // 3) Risum push with keep_remote_assets: session + get content + save (3 reqs)
            for _ in 0..8 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock keep_remote_assets server timed out");
                let url = req.url().to_string();
                let mut body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body);

                let resp = match (req.method().as_str(), url.as_str()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("GET", "/api/resources/content/bot_keep_1") => {
                        tiny_http::Response::from_string(bot_remote.to_string())
                    }
                    ("GET", "/api/resources/content/mod_keep_1") => {
                        tiny_http::Response::from_string(mod_remote.to_string())
                    }
                    ("POST", "/api/resources/save") => {
                        let parsed: Value = serde_json::from_slice(&body).unwrap();
                        if parsed["id"] == "bot_keep_1" {
                            let pkg = &parsed["model"]["package"];
                            assert_eq!(pkg["portraitImageId"], "image-0");
                            assert_eq!(pkg["images"].as_array().unwrap().len(), 1);
                            assert_eq!(pkg["images"][0]["blobHash"], remote_hash_c);
                            assert_eq!(pkg["nativeRisu"]["assets"].as_array().unwrap().len(), 1);
                            assert_eq!(pkg["nativeRisu"]["card"]["assets"].as_array().unwrap().len(), 1);
                            assert_eq!(pkg["nativeRisu"]["module"]["assets"].as_array().unwrap().len(), 1);
                            assert_eq!(
                                pkg["nativeRisu"]["card"]["first_mes"],
                                "Patched on Linux without assets!"
                            );
                            tiny_http::Response::from_string(
                                r#"{"saved":{"id":"bot_keep_1","revision":5},"created":false}"#,
                            )
                        } else {
                            let pkg = &parsed["model"]["package"];
                            assert_eq!(pkg["images"].as_array().unwrap().len(), 1);
                            assert_eq!(pkg["nativeRisu"]["assets"].as_array().unwrap().len(), 1);
                            assert_eq!(pkg["nativeRisu"]["module"]["assets"].as_array().unwrap().len(), 1);
                            assert_eq!(
                                pkg["nativeRisu"]["module"]["description"],
                                "Updated module text!"
                            );
                            tiny_http::Response::from_string(
                                r#"{"saved":{"id":"mod_keep_1","revision":3},"created":false}"#,
                            )
                        }
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
        });

        // 1) Without keep_remote_assets, empty local assets + remote assets must fail safely
        let blocked = push_to_uimori(
            &bot_dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            blocked.to_string().contains("--keep-remote-assets"),
            "unexpected guard error: {blocked}"
        );
        assert_eq!(get_uimori_link(&bot_dir).unwrap().last_revision, Some(4));

        // 2) With keep_remote_assets, charx updates in place and keeps remote images & link hashes
        let bot_res = push_to_uimori(
            &bot_dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: true,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(bot_res.synced_in_place);
        assert_eq!(bot_res.revision, Some(5));
        let updated_link = get_uimori_link(&bot_dir).unwrap();
        assert_eq!(updated_link.last_revision, Some(5));
        assert_eq!(updated_link.asset_hashes, prior_hashes);

        // 3) With keep_remote_assets, risum module updates in place and keeps remote assets
        let mod_res = push_to_uimori(
            &mod_dir,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: true,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(mod_res.synced_in_place);
        assert_eq!(mod_res.revision, Some(3));

        handle.join().unwrap();

        // 4) Rejects keep_remote_assets for create_new or unlinked workspace
        let unlinked_dir = stage.path().join("unlinked_ws");
        init_workspace(&unlinked_dir, ArtifactKind::Charx, "Unlinked").unwrap();
        let req_keep = UimoriPushRequest {
            base_url,
            access_token: None,
            create_chat: false,
            force_rehash: false,
            keep_remote_assets: true,
            content_kind: None,
            ..Default::default()
        };
        assert!(push_to_uimori_as_new(&bot_dir, &req_keep).is_err());
        assert!(push_to_uimori(&unlinked_dir, &req_keep).is_err());
    }

    #[test]
    fn list_uimori_library_excludes_native_works_and_native_presets() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        let handle = thread::spawn(move || {
            for _ in 0..2 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock library filter server timed out");
                let resp = match req.url() {
                    "/api/session" => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    "/api/library?view=summary" => tiny_http::Response::from_string(
                        json!({
                            "contents": [
                                {"id": "bot_risu", "revision": 3, "kind": "bot", "title": "RisuBot", "hasPackage": true},
                                {"id": "mod_risu", "revision": 2, "kind": "module", "title": "RisuMod", "hasPackage": true},
                                {"id": "work_native_clean", "revision": 1, "kind": "bot", "format": "native-work-v1", "title": "NativeWork"},
                                {"id": "work_native_with_pkg", "revision": 1, "kind": "bot", "format": "native-work-v1", "title": "NativeWorkPkg", "hasPackage": true},
                                {"id": "plain_no_pkg", "revision": 1, "kind": "bot", "title": "PlainDoc", "hasPackage": false}
                            ],
                            "promptPresets": [
                                {"id": "pr_risu", "revision": 4, "title": "Pheme Risu", "role": "main", "programKind": "risu"},
                                {"id": "pr_legacy", "revision": 1, "title": "Legacy Preset", "role": "translation"},
                                {"id": "pr_native_summary", "revision": 2, "title": "Pheme Native", "role": "main", "programKind": "native-semantic"},
                                {"id": "pr_native_full", "revision": 2, "title": "Native Full", "role": "main", "program": {"kind": "native-semantic", "version": 1}},
                                {"id": "pr_unknown", "revision": 1, "title": "Future Preset", "role": "main", "programKind": "future-v2"}
                            ]
                        })
                        .to_string(),
                    ),
                    other => panic!("Unexpected request: {other}"),
                };
                let _ = req.respond(resp);
            }
        });

        let list = list_uimori_library(&base_url, None).unwrap();
        handle.join().unwrap();

        let summary: Vec<(&str, &str, ArtifactKind)> = list
            .iter()
            .map(|item| (item.id.as_str(), item.resource_kind.as_str(), item.artifact_kind))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("bot_risu", "content", ArtifactKind::Charx),
                ("mod_risu", "content", ArtifactKind::Risum),
                ("pr_risu", "prompt-preset", ArtifactKind::Risup),
                ("pr_legacy", "prompt-preset", ArtifactKind::Risup),
            ]
        );
    }

    #[test]
    fn explicit_pull_and_sync_reject_native_work_and_native_preset_without_create_new_hint() {
        let stage = tempfile::tempdir().unwrap();
        let charx_ws = stage.path().join("charx_ws");
        let risup_ws = stage.path().join("risup_ws");
        init_workspace(&charx_ws, ArtifactKind::Charx, "LinkedBot").unwrap();
        init_workspace(&risup_ws, ArtifactKind::Risup, "LinkedPreset").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        save_uimori_link(
            &charx_ws,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "work_native_1".into(),
                title: "LinkedBot".into(),
                last_revision: Some(1),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();
        save_uimori_link(
            &risup_ws,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "prompt-preset".into(),
                target_id: "preset_native_2".into(),
                title: "LinkedPreset".into(),
                last_revision: Some(1),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let handle = thread::spawn(move || {
            for _ in 0..15 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock native guard server timed out");
                let resp = match (req.method().as_str(), req.url()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("GET", "/api/content/work_native_1/risu-export") => {
                        tiny_http::Response::from_string(
                            r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                        )
                        .with_status_code(409)
                    }
                    ("GET", "/api/resources/content/work_native_1") => {
                        tiny_http::Response::from_string(
                            r#"{"id":"work_native_1","revision":9,"kind":"bot","format":"native-work-v1","title":"Native Work","description":"","work":{}}"#,
                        )
                    }
                    ("GET", "/api/prompt-presets/preset_native_1/risu-export") => {
                        tiny_http::Response::from_string(
                            r#"{"code":"NATIVE_PRESET_RISUP_UNSUPPORTED"}"#,
                        )
                        .with_status_code(400)
                    }
                    ("GET", "/api/prompt-presets/preset_native_2/risu-export") => {
                        tiny_http::Response::from_string(
                            r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                        )
                        .with_status_code(409)
                    }
                    ("GET", "/api/resources/prompt-preset/preset_native_2") => {
                        tiny_http::Response::from_string(
                            r#"{"id":"preset_native_2","revision":4,"title":"Pheme Native","role":"main","program":{"kind":"native-semantic","version":1}}"#,
                        )
                    }
                    ("GET", "/api/content/bot_broken/risu-export") => {
                        tiny_http::Response::from_string(
                            r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                        )
                        .with_status_code(409)
                    }
                    ("GET", "/api/resources/content/bot_broken") => {
                        tiny_http::Response::from_string(
                            r#"{"id":"bot_broken","revision":1,"kind":"module","title":"BrokenMod","package":{}}"#,
                        )
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
        });

        // 1) Pull native-work-v1 content -> clear Korean native-work error, no --create-new
        let pull_work_err = pull_from_uimori(
            &UimoriPullRequest {
                base_url: base_url.clone(),
                access_token: None,
                resource_kind: "content".into(),
                target_id: "work_native_1".into(),
            },
            &stage.path().join("pull_work"),
        )
        .unwrap_err()
        .to_string();
        assert!(pull_work_err.contains("네이티브 작품"), "{pull_work_err}");
        assert!(pull_work_err.contains("native-work-v1"), "{pull_work_err}");
        assert!(pull_work_err.contains("Uimori 스튜디오"), "{pull_work_err}");
        assert!(pull_work_err.contains("resource_patch"), "{pull_work_err}");
        assert!(!pull_work_err.contains("--create-new"), "{pull_work_err}");

        // 2) Pull native-semantic preset (direct 400 code) -> clear Korean native-preset error
        let pull_preset_err = pull_from_uimori(
            &UimoriPullRequest {
                base_url: base_url.clone(),
                access_token: None,
                resource_kind: "prompt-preset".into(),
                target_id: "preset_native_1".into(),
            },
            &stage.path().join("pull_preset_1"),
        )
        .unwrap_err()
        .to_string();
        assert!(pull_preset_err.contains("네이티브 창작 프리셋"), "{pull_preset_err}");
        assert!(pull_preset_err.contains("native-semantic"), "{pull_preset_err}");
        assert!(pull_preset_err.contains("Uimori 스튜디오"), "{pull_preset_err}");
        assert!(pull_preset_err.contains("resource_patch"), "{pull_preset_err}");
        assert!(!pull_preset_err.contains("--create-new"), "{pull_preset_err}");

        // 3) Pull native-semantic preset (fallback metadata probe on 409)
        let pull_preset_probe_err = pull_from_uimori(
            &UimoriPullRequest {
                base_url: base_url.clone(),
                access_token: None,
                resource_kind: "prompt-preset".into(),
                target_id: "preset_native_2".into(),
            },
            &stage.path().join("pull_preset_2"),
        )
        .unwrap_err()
        .to_string();
        assert!(
            pull_preset_probe_err.contains("네이티브 창작 프리셋"),
            "{pull_preset_probe_err}"
        );
        assert!(
            !pull_preset_probe_err.contains("--create-new"),
            "{pull_preset_probe_err}"
        );

        // 4) Non-native broken Risu module still surfaces original HTTP 409 error
        let pull_broken_err = pull_from_uimori(
            &UimoriPullRequest {
                base_url: base_url.clone(),
                access_token: None,
                resource_kind: "content".into(),
                target_id: "bot_broken".into(),
            },
            &stage.path().join("pull_broken"),
        )
        .unwrap_err()
        .to_string();
        assert!(pull_broken_err.contains("409"), "{pull_broken_err}");
        assert!(
            pull_broken_err.contains("RISU_EXPORT_MODULE_UNSUPPORTED"),
            "{pull_broken_err}"
        );
        assert!(!pull_broken_err.contains("네이티브 작품"), "{pull_broken_err}");

        // 5) In-place sync against native-work-v1 -> clear Korean error without --create-new
        let sync_work_err = push_to_uimori(
            &charx_ws,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(sync_work_err.contains("네이티브 작품"), "{sync_work_err}");
        assert!(sync_work_err.contains("native-work-v1"), "{sync_work_err}");
        assert!(sync_work_err.contains("Uimori 스튜디오"), "{sync_work_err}");
        assert!(sync_work_err.contains("resource_patch"), "{sync_work_err}");
        assert!(!sync_work_err.contains("--create-new"), "{sync_work_err}");

        // 6) In-place sync against native-semantic preset -> clear Korean error without --create-new
        let sync_preset_err = push_to_uimori(
            &risup_ws,
            &UimoriPushRequest {
                base_url,
                access_token: None,
                create_chat: false,
                force_rehash: false,
                keep_remote_assets: false,
                content_kind: None,
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(sync_preset_err.contains("네이티브 창작 프리셋"), "{sync_preset_err}");
        assert!(sync_preset_err.contains("native-semantic"), "{sync_preset_err}");
        assert!(sync_preset_err.contains("Uimori 스튜디오"), "{sync_preset_err}");
        assert!(sync_preset_err.contains("resource_patch"), "{sync_preset_err}");
        assert!(!sync_preset_err.contains("--create-new"), "{sync_preset_err}");

        handle.join().unwrap();
    }

    #[test]
    fn frictionless_sync_updates_ahead_remote_while_honoring_explicit_cas_target_id_empty_wipe_and_dry_run(
    ) {
        let stage = tempfile::tempdir().unwrap();
        let linked_ws = stage.path().join("linked_ws");
        init_workspace(&linked_ws, ArtifactKind::Charx, "FrictionlessBot").unwrap();
        let mut doc = load_workspace(&linked_ws).unwrap();
        doc.first_message = "Agent frictionless update".into();
        save_workspace(&linked_ws, &doc).unwrap();

        let unlinked_ws = stage.path().join("unlinked_ws");
        init_workspace(&unlinked_ws, ArtifactKind::Charx, "RelinkedBot").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        save_uimori_link(
            &linked_ws,
            &UimoriLinkState {
                base_url: base_url.clone(),
                resource_kind: "content".into(),
                target_id: "bot_v062".into(),
                title: "FrictionlessBot".into(),
                last_revision: Some(3),
                asset_hashes: BTreeMap::new(),
                asset_stats: BTreeMap::new(),
            },
        )
        .unwrap();

        let remote_hash = "b".repeat(64);
        let handle = thread::spawn(move || {
            let mut current_rev = 7i64;
            let mut has_remote_asset = true;
            for _ in 0..10 {
                let mut req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock v062 server timed out");
                let url = req.url().to_string();
                let mut body = Vec::new();
                let _ = req.as_reader().read_to_end(&mut body);

                let resp = match (req.method().as_str(), url.as_str()) {
                    ("GET", "/api/session") => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    ("GET", "/api/resources/content/bot_v062") => {
                        let images = if has_remote_asset {
                            json!([{
                                "id": "image-0",
                                "title": "main",
                                "description": "",
                                "blobHash": remote_hash,
                                "mime": "image/webp",
                                "allowedUse": "profile"
                            }])
                        } else {
                            json!([])
                        };
                        let assets = if has_remote_asset {
                            json!([{
                                "name": "main",
                                "uri": "embeded://assets/icon/main.webp",
                                "imageId": "image-0"
                            }])
                        } else {
                            json!([])
                        };
                        let payload = json!({
                            "id": "bot_v062",
                            "revision": current_rev,
                            "kind": "bot",
                            "title": "FrictionlessBot",
                            "description": "",
                            "text": "",
                            "loading": "pinned",
                            "relatedIds": ["mod_1"],
                            "package": {
                                "version": 2,
                                "images": images,
                                "portraitImageId": if has_remote_asset { json!("image-0") } else { Value::Null },
                                "nativeRisu": {
                                    "version": 1,
                                    "card": { "name": "FrictionlessBot", "assets": [] },
                                    "module": { "assets": [["bgm", "embeded://__risu_module__/0.webp", "webp"]] },
                                    "assets": assets,
                                    "sourceHash": "0".repeat(64)
                                }
                            }
                        });
                        tiny_http::Response::from_string(payload.to_string())
                    }
                    ("POST", "/api/resources/save") => {
                        let parsed: Value = serde_json::from_slice(&body).unwrap();
                        assert_eq!(parsed["id"], "bot_v062");
                        assert_eq!(parsed["expectedRevision"], current_rev);
                        assert_eq!(parsed["model"]["loading"], "pinned");
                        assert_eq!(parsed["model"]["relatedIds"], json!(["mod_1"]));
                        let pkg = &parsed["model"]["package"];
                        if current_rev == 8 {
                            assert_eq!(pkg["images"].as_array().unwrap().len(), 0);
                            assert!(pkg.get("portraitImageId").is_none());
                            assert_eq!(pkg["nativeRisu"]["assets"].as_array().unwrap().len(), 0);
                            assert_eq!(pkg["nativeRisu"]["module"]["assets"].as_array().unwrap().len(), 0);
                            has_remote_asset = false;
                        }
                        current_rev += 1;
                        tiny_http::Response::from_string(
                            json!({
                                "saved": { "id": "bot_v062", "revision": current_rev },
                                "created": false
                            })
                            .to_string(),
                        )
                    }
                    other => panic!("Unexpected request: {other:?}"),
                };
                let _ = req.respond(resp);
            }
            (current_rev, has_remote_asset)
        });

        let preview = preview_push_to_uimori(
            &linked_ws,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                keep_remote_assets: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(preview["dry_run"], true);
        assert_eq!(preview["mode"], "in_place");
        assert_eq!(preview["remote_revision"], 7);
        assert_eq!(get_uimori_link(&linked_ws).unwrap().last_revision, Some(3));

        let synced = push_to_uimori(
            &linked_ws,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                create_chat: false,
                keep_remote_assets: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(synced.synced_in_place);
        assert_eq!(synced.revision, Some(8));
        assert_eq!(get_uimori_link(&linked_ws).unwrap().last_revision, Some(8));

        let stale_err = push_to_uimori(
            &linked_ws,
            &UimoriPushRequest {
                base_url: base_url.clone(),
                create_chat: false,
                keep_remote_assets: true,
                expected_revision: Some(3),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(stale_err.contains("r3, 서재 r8"), "{stale_err}");

        let wiped = push_to_uimori(
            &unlinked_ws,
            &UimoriPushRequest {
                base_url,
                create_chat: false,
                allow_empty_assets: true,
                target_id: Some("bot_v062".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(wiped.synced_in_place);
        assert_eq!(wiped.revision, Some(9));
        let new_link = get_uimori_link(&unlinked_ws).unwrap();
        assert_eq!(new_link.target_id, "bot_v062");
        assert_eq!(new_link.last_revision, Some(9));

        let (final_rev, has_remote_asset) = handle.join().unwrap();
        assert_eq!(final_rev, 9);
        assert!(!has_remote_asset);
    }

    #[test]
    fn audit_all_uimori_skips_native_items_and_explicit_audit_reports_native_error() {
        let src_stage = tempfile::tempdir().unwrap();
        init_workspace(src_stage.path(), ArtifactKind::Charx, "AuditRisuBot").unwrap();
        let (_, _, charx_bytes) = pack_to_bytes(src_stage.path()).unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        let handle = thread::spawn(move || {
            for _ in 0..7 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock audit server timed out");
                let resp = match req.url() {
                    "/api/session" => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    "/api/library?view=summary" => tiny_http::Response::from_string(
                        json!({
                            "contents": [
                                {"id": "bot_ok", "revision": 1, "kind": "bot", "title": "AuditRisuBot", "hasPackage": true},
                                {"id": "work_native", "revision": 1, "kind": "bot", "format": "native-work-v1", "title": "SkipNativeWork"}
                            ],
                            "promptPresets": [
                                {"id": "preset_native", "revision": 1, "title": "SkipNativePreset", "role": "main", "programKind": "native-semantic"}
                            ]
                        })
                        .to_string(),
                    ),
                    "/api/content/bot_ok/risu-export" => {
                        tiny_http::Response::from_data(charx_bytes.clone())
                            .with_header(
                                tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"1"[..])
                                    .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Disposition"[..],
                                    &b"attachment; filename=\"uimori.charx\""[..],
                                )
                                .unwrap(),
                            )
                    }
                    "/api/content/work_native/risu-export" => {
                        tiny_http::Response::from_string(
                            r#"{"code":"RISU_EXPORT_MODULE_UNSUPPORTED"}"#,
                        )
                        .with_status_code(409)
                    }
                    "/api/resources/content/work_native" => tiny_http::Response::from_string(
                        r#"{"id":"work_native","revision":1,"kind":"bot","format":"native-work-v1","title":"SkipNativeWork","description":"","work":{}}"#,
                    ),
                    other => panic!("Unexpected audit request (native item leaked?): {other}"),
                };
                let _ = req.respond(resp);
            }
        });

        let bulk = crate::ops::execute_diagnose_op_with_auth(
            crate::ops::DiagnoseOpRequest {
                action: "audit".into(),
                all_uimori: true,
                base_url: Some(base_url.clone()),
                ..Default::default()
            },
            |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
        )
        .unwrap();
        assert_eq!(bulk["total"], 1);
        assert_eq!(bulk["passed"], 1);
        assert_eq!(bulk["failed"], 0);

        let single_err = crate::ops::execute_diagnose_op_with_auth(
            crate::ops::DiagnoseOpRequest {
                action: "audit".into(),
                uimori_id: Some("work_native".into()),
                resource_kind: Some("content".into()),
                base_url: Some(base_url),
                ..Default::default()
            },
            |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
        )
        .unwrap_err();
        assert!(single_err.contains("네이티브 작품"), "{single_err}");
        assert!(!single_err.contains("--create-new"), "{single_err}");

        handle.join().unwrap();
    }

    #[test]
    fn pull_auto_detects_prompt_preset_on_404_and_uimori_list_filters_by_query_and_kind() {
        let src_stage = tempfile::tempdir().unwrap();
        init_workspace(src_stage.path(), ArtifactKind::Risup, "AutoPreset").unwrap();
        let (_, _, risup_bytes) = pack_to_bytes(src_stage.path()).unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        let handle = thread::spawn(move || {
            for _ in 0..8 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock auto-detect server timed out");
                let resp = match req.url() {
                    "/api/session" => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    "/api/library?view=summary" => tiny_http::Response::from_string(
                        json!({
                            "contents": [
                                {"id": "bot_alpha", "revision": 1, "kind": "bot", "title": "Dragon Knight", "hasPackage": true},
                                {"id": "mod_beta", "revision": 2, "kind": "module", "title": "UI Pack", "hasPackage": true}
                            ],
                            "promptPresets": [
                                {"id": "preset_42", "revision": 3, "title": "AutoPreset", "role": "main", "programKind": "risu"}
                            ]
                        })
                        .to_string(),
                    ),
                    "/api/content/preset_42/risu-export" => {
                        tiny_http::Response::from_string(r#"{"error":"not found"}"#)
                            .with_status_code(404)
                    }
                    "/api/prompt-presets/preset_42/risu-export" => {
                        tiny_http::Response::from_data(risup_bytes.clone())
                            .with_header(
                                tiny_http::Header::from_bytes(&b"X-Uimori-Revision"[..], &b"3"[..])
                                    .unwrap(),
                            )
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Disposition"[..],
                                    &b"attachment; filename=\"auto.risup\""[..],
                                )
                                .unwrap(),
                            )
                    }
                    other => panic!("Unexpected auto-detect request: {other}"),
                };
                let _ = req.respond(resp);
            }
        });

        let filtered = crate::ops::execute_unpack_op(
            crate::ops::UnpackOpRequest {
                action: "uimori_list".into(),
                base_url: Some(base_url.clone()),
                resource_kind: Some("prompt-preset".into()),
                query: Some("autopreset".into()),
                ..Default::default()
            },
            |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
        )
        .unwrap();
        assert_eq!(filtered["total_count"], 3);
        assert_eq!(filtered["count"], 1);
        assert_eq!(filtered["items"][0]["id"], "preset_42");

        let pull_stage = tempfile::tempdir().unwrap();
        let pulled = crate::ops::execute_unpack_op(
            crate::ops::UnpackOpRequest {
                action: "uimori_pull".into(),
                target_dir: Some(pull_stage.path().to_string_lossy().to_string()),
                target_id: Some("preset_42".into()),
                resource_kind: None,
                base_url: Some(base_url.clone()),
                ..Default::default()
            },
            |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
        )
        .unwrap();
        assert_eq!(pulled["artifact_kind"], "risup");
        let link = get_uimori_link(pull_stage.path()).unwrap();
        assert_eq!(link.resource_kind, "prompt-preset");
        assert_eq!(link.target_id, "preset_42");

        let audit = crate::ops::execute_diagnose_op_with_auth(
            crate::ops::DiagnoseOpRequest {
                action: "audit".into(),
                target_id: Some("preset_42".into()),
                resource_kind: None,
                base_url: Some(base_url),
                ..Default::default()
            },
            |u, t, _| (u.unwrap_or_default().to_string(), t.map(str::to_string)),
        )
        .unwrap();
        assert_eq!(audit["ok"], true);
        assert_eq!(audit["passed"], 1);

        handle.join().unwrap();
    }

    #[test]
    fn sync_content_surfaces_actionable_errors_for_unsupported_or_rejected_assets() {
        let ws = tempfile::tempdir().unwrap();
        init_workspace(ws.path(), ArtifactKind::Charx, "BadAssetBot").unwrap();
        let bad_dir = ws.path().join("assets").join("other");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(bad_dir.join("mystery.bin"), b"not-an-image").unwrap();

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base_url = format!("http://{addr}");

        let handle = thread::spawn(move || {
            for _ in 0..2 {
                let req = server
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .expect("mock error server timed out");
                let resp = match req.url() {
                    "/api/session" => tiny_http::Response::from_string(
                        r#"{"required":false,"authenticated":true}"#,
                    ),
                    "/api/resources/content/bot_err" => tiny_http::Response::from_string(
                        json!({
                            "id": "bot_err",
                            "revision": 1,
                            "kind": "bot",
                            "title": "BadAssetBot",
                            "description": "",
                            "text": "",
                            "package": {
                                "version": 2,
                                "images": [],
                                "nativeRisu": {
                                    "version": 1,
                                    "card": { "name": "BadAssetBot", "assets": [] },
                                    "assets": []
                                }
                            }
                        })
                        .to_string(),
                    ),
                    other => panic!("Unexpected request: {other}"),
                };
                let _ = req.respond(resp);
            }
        });

        let err = push_to_uimori(
            ws.path(),
            &UimoriPushRequest {
                base_url,
                target_id: Some("bot_err".into()),
                ..Default::default()
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("assets/other/mystery.bin") && err.contains("PNG·JPEG·WebP·GIF·AVIF"),
            "expected actionable asset error, got: {err}"
        );
        handle.join().unwrap();
    }
}
