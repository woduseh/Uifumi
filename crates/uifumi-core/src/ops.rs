use crate::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset,
        delete_workspace_assets_batch, get_or_create_thumbnail, import_asset_bytes_with_options,
        import_asset_files_with_options, list_workspace_assets,
        optimize_assets_webp_with_options, preview_optimize_assets_webp, read_asset_original,
        rename_workspace_asset, rename_workspace_assets_batch, validate_asset_subdir,
        UploadedAssetBytes, ASSET_OUTPUT_END, ASSET_OUTPUT_START,
    },
    cbs::Severity,
    codec_charx::sanitize_rel_path,
    danbooru::{search_tags, search_tags_batch, validate_tags},
    diagnose::{
        diagnose_workspace, diagnose_workspaces_parallel, discover_workspaces, parallel_map,
        DiagnosisReport,
    },
    diff::diff_targets,
    doctor::{
        unpack_and_verify_fast, verify_archive_roundtrip, verify_targets_roundtrip_parallel,
        verify_workspace_roundtrip,
    },
    refactor::rename_variable_in_doc,
    simulate::{
        simulate_single_regex, simulate_workspace, simulate_workspace_batch, SimChatMessage,
        SimulateCaseOverride, SimulateRequest, SimulateResult,
    },
    store::notify_studio_workspace_changed,
    test_runner::{discover_test_suites, run_workspace_tests, TestScenario},
    uimori::{
        get_uimori_link, list_uimori_library, preview_push_to_uimori, pull_from_uimori,
        push_to_uimori, UimoriPullRequest, UimoriPushRequest,
    },
    workspace::{
        init_workspace, load_workspace, pack_from_dir, pack_to_bytes, summarize, unpack_to_dir,
        ArtifactKind, RegexItem,
    },
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct OpImageContent {
    pub data_base64: String,
    pub mime_type: String,
}

#[derive(Debug, Clone)]
pub struct OpCallOutput {
    pub payload: Value,
    pub images: Vec<OpImageContent>,
}

impl OpCallOutput {
    pub fn json(payload: Value) -> Self {
        Self {
            payload,
            images: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_action_unpack() -> String {
    "unpack".into()
}

fn default_action_pack() -> String {
    "pack".into()
}

fn default_action_diagnose() -> String {
    "diagnose".into()
}

fn default_action_refactor() -> String {
    "rename_variable".into()
}

fn default_sim_mode() -> String {
    "editdisplay".into()
}

fn default_sim_action() -> String {
    "run".into()
}

fn default_user_name() -> String {
    "User".into()
}

fn default_danbooru_limit() -> usize {
    20
}

fn default_regex_type_str() -> String {
    "editdisplay".into()
}

fn deserialize_string_map<'de, D>(deserializer: D) -> Result<BTreeMap<String, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<BTreeMap<String, Value>>::deserialize(deserializer)?;
    let mut out = BTreeMap::new();
    if let Some(map) = opt {
        for (k, v) in map {
            out.insert(
                k,
                v.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| v.to_string()),
            );
        }
    }
    Ok(out)
}

fn require_non_empty<'a>(val: Option<&'a str>, field: &str) -> Result<&'a str, String> {
    val.filter(|s| !s.is_empty())
        .ok_or_else(|| format!("필수 인자가 누락되었습니다: {field}"))
}

pub fn parse_artifact_kind(raw: &str) -> Result<ArtifactKind, String> {
    match raw {
        "charx" => Ok(ArtifactKind::Charx),
        "risum" => Ok(ArtifactKind::Risum),
        "risup" => Ok(ArtifactKind::Risup),
        other => Err(format!("지원하지 않는 아티팩트 종류입니다: {other}")),
    }
}

fn parse_severity_filter(raw: Option<&str>) -> Result<Option<Severity>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some("error") => Ok(Some(Severity::Error)),
        Some("warning") => Ok(Some(Severity::Warning)),
        Some("info") => Ok(Some(Severity::Info)),
        Some(other) => Err(format!(
            "지원하지 않는 severity 필터입니다: '{other}' (허용: error, warning, info)"
        )),
    }
}

fn ensure_unpack_overwrite_allowed(dst: &Path, overwrite: bool) -> Result<bool, String> {
    let occupied = crate::workspace::target_has_content(dst).map_err(|e| e.to_string())?;
    if occupied && !overwrite {
        return Err(format!(
            "대상 폴더에 기존 파일이 있습니다. 새 폴더를 선택하거나 기존 공방 교체를 명시하세요 (--overwrite 또는 overwrite: true): {}",
            dst.display()
        ));
    }
    if occupied && (!dst.join("uifumi.yaml").is_file() || dst.join(".git").exists()
        || dst.is_symlink() || dst.file_name().is_none()) {
        return Err("기존 공방 폴더만 교체할 수 있습니다. 저장소 루트나 링크가 아닌 새 폴더를 선택하세요.".into());
    }
    Ok(occupied)
}

fn create_workspace_at(
    dst: &Path,
    replace: bool,
    build: impl FnOnce(&Path) -> Result<Value, String>,
) -> Result<Value, String> {
    let mut result = if replace {
        let parent = dst.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let stage = tempfile::Builder::new().prefix(".uifumi-stage-")
            .tempdir_in(parent).map_err(|e| e.to_string())?;
        let mut result = build(stage.path())?;
        let backup = parent.join(format!(".uifumi-backup-{}", uuid::Uuid::new_v4()));
        fs::rename(dst, &backup).map_err(|e| format!("기존 공방 백업 실패: {e}"))?;
        if let Err(e) = fs::rename(stage.path(), dst) {
            fs::rename(&backup, dst).map_err(|restore| format!(
                "공방 교체 실패: {e}. 복원 실패: {restore}. 기존 공방 위치: {}", backup.display()
            ))?;
            return Err(format!("공방 교체 실패, 기존 공방을 복원했습니다: {e}"));
        }
        result["backup_dir"] = json!(backup.display().to_string());
        result
    } else {
        build(dst)?
    };
    result["workspace_dir"] = json!(dst.display().to_string());
    notify_studio_workspace_changed(dst, &[]);
    Ok(result)
}

pub fn expand_workspace_targets(
    explicit_dirs: &[String],
    root_dir: Option<&str>,
) -> Result<Option<Vec<PathBuf>>, String> {
    let cleaned: Vec<&str> = explicit_dirs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let root = root_dir.map(str::trim).filter(|s| !s.is_empty());

    if cleaned.is_empty() && root.is_none() {
        return Ok(None);
    }

    let mut out: Vec<PathBuf> = Vec::new();
    for raw in cleaned {
        let p = PathBuf::from(raw);
        if p.join("uifumi.yaml").is_file() {
            out.push(p);
        } else {
            let discovered = discover_workspaces(&p).map_err(|e| e.to_string())?;
            if discovered.is_empty() {
                out.push(p);
            } else {
                out.extend(discovered);
            }
        }
    }
    if let Some(root_p) = root {
        let discovered = discover_workspaces(Path::new(root_p)).map_err(|e| e.to_string())?;
        out.extend(discovered);
    }
    out.sort();
    out.dedup();
    if out.is_empty() {
        return Err("지정한 경로에서 uifumi.yaml 공방을 찾지 못했습니다.".into());
    }
    Ok(Some(out))
}

#[derive(Debug, Default, Clone)]
pub struct DiagnoseOutputFilter<'a> {
    pub include_var_refs: bool,
    pub var_name: Option<&'a str>,
    pub severity: Option<Severity>,
    pub section: Option<&'a str>,
    pub limit: Option<usize>,
    pub offset: usize,
    pub summary_only: bool,
}

pub fn format_diagnosis_payload(
    report: DiagnosisReport,
    include_var_refs: bool,
    var_name_filter: Option<&str>,
) -> Result<Value, String> {
    format_diagnosis_payload_filtered(
        report,
        &DiagnoseOutputFilter {
            include_var_refs,
            var_name: var_name_filter,
            ..Default::default()
        },
    )
}

pub fn format_diagnosis_payload_filtered(
    mut report: DiagnosisReport,
    filter: &DiagnoseOutputFilter<'_>,
) -> Result<Value, String> {
    let var_count = report.var_references.len();
    let total_findings_unfiltered = report.findings.len();

    let mut filtered_findings: Vec<_> = report
        .findings
        .into_iter()
        .filter(|f| filter.severity.as_ref().is_none_or(|sev| &f.severity == sev))
        .filter(|f| {
            filter
                .section
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none_or(|sec| f.section.eq_ignore_ascii_case(sec))
        })
        .collect();

    let matched_findings = filtered_findings.len();
    let mut truncated = false;
    let findings_out = if filter.summary_only {
        truncated = matched_findings > 0;
        None
    } else {
        if filter.offset > 0 {
            if filter.offset >= filtered_findings.len() {
                filtered_findings.clear();
            } else {
                filtered_findings.drain(0..filter.offset);
            }
        }
        if let Some(lim) = filter.limit {
            if filtered_findings.len() > lim {
                filtered_findings.truncate(lim);
                truncated = true;
            }
        }
        Some(filtered_findings)
    };

    let mut obj = serde_json::Map::new();
    obj.insert("ok".into(), Value::Bool(report.ok));
    obj.insert("error_count".into(), json!(report.error_count));
    obj.insert("warning_count".into(), json!(report.warning_count));
    obj.insert("var_count".into(), json!(var_count));
    obj.insert("total_findings".into(), json!(total_findings_unfiltered));
    if matched_findings != total_findings_unfiltered {
        obj.insert("matched_findings".into(), json!(matched_findings));
    }
    if truncated {
        obj.insert("truncated".into(), Value::Bool(true));
    }
    if let Some(findings) = findings_out {
        obj.insert(
            "findings".into(),
            serde_json::to_value(findings).map_err(|e| e.to_string())?,
        );
    }

    if let Some(target_var) = filter.var_name.filter(|s| !s.is_empty()) {
        report.var_references.retain(|k, _| k == target_var);
        obj.insert(
            "var_references".into(),
            serde_json::to_value(report.var_references).map_err(|e| e.to_string())?,
        );
    } else if filter.include_var_refs {
        obj.insert(
            "var_references".into(),
            serde_json::to_value(report.var_references).map_err(|e| e.to_string())?,
        );
    }

    Ok(Value::Object(obj))
}

pub fn format_simulate_payload(res: SimulateResult, include_all_stages: bool) -> Result<Value, String> {
    if include_all_stages {
        return serde_json::to_value(res).map_err(|e| e.to_string());
    }

    let mut obj = serde_json::Map::new();
    obj.insert(
        "active_lore".into(),
        serde_json::to_value(&res.active_lore).map_err(|e| e.to_string())?,
    );
    if !res.prompt_blocks.is_empty() {
        obj.insert(
            "prompt_blocks".into(),
            serde_json::to_value(&res.prompt_blocks).map_err(|e| e.to_string())?,
        );
    }
    if !res.compiled_messages.is_empty() {
        obj.insert(
            "compiled_messages".into(),
            serde_json::to_value(&res.compiled_messages).map_err(|e| e.to_string())?,
        );
    }
    if !res.unexpanded_cbs.is_empty() {
        obj.insert(
            "unexpanded_cbs".into(),
            serde_json::to_value(&res.unexpanded_cbs).map_err(|e| e.to_string())?,
        );
    }
    if res.after_lua != res.before_text {
        obj.insert("before_text".into(), Value::String(res.before_text.clone()));
        obj.insert("after_lua".into(), Value::String(res.after_lua.clone()));
    }
    if res.after_cbs != res.after_regex {
        obj.insert("after_cbs".into(), Value::String(res.after_cbs));
    }
    obj.insert("after_regex".into(), Value::String(res.after_regex));
    if !res.applied_regex.is_empty() {
        obj.insert(
            "applied_regex".into(),
            serde_json::to_value(res.applied_regex).map_err(|e| e.to_string())?,
        );
    }
    if !res.lua_logs.is_empty() {
        obj.insert(
            "lua_logs".into(),
            serde_json::to_value(res.lua_logs).map_err(|e| e.to_string())?,
        );
    }
    if let Some(err) = res.lua_error {
        obj.insert("lua_error".into(), Value::String(err));
    }
    if !res.trigger_traces.is_empty() {
        obj.insert(
            "trigger_traces".into(),
            serde_json::to_value(res.trigger_traces).map_err(|e| e.to_string())?,
        );
    }
    if !res.resolved_variables.is_empty() {
        obj.insert(
            "resolved_variables".into(),
            serde_json::to_value(res.resolved_variables).map_err(|e| e.to_string())?,
        );
    }
    obj.insert("estimated_tokens".into(), json!(res.estimated_tokens));
    Ok(Value::Object(obj))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnpackOpRequest {
    #[serde(default = "default_action_unpack")]
    pub action: String,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub target_dir: Option<String>,
    #[serde(default)]
    pub workspace_dir: Option<String>,
    #[serde(default = "default_true")]
    pub verify: bool,
    #[serde(default)]
    pub overwrite: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub resource_kind: Option<String>,
    #[serde(default)]
    pub target_id: Option<String>,
    #[serde(default)]
    pub uimori_id: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
}

pub fn execute_unpack_op<F>(req: UnpackOpRequest, resolve_auth: F) -> Result<Value, String>
where
    F: FnOnce(Option<&str>, Option<&str>, Option<&str>) -> (String, Option<String>),
{
    match req.action.as_str() {
        "unpack" => {
            let src = Path::new(require_non_empty(req.source_path.as_deref(), "source_path")?);
            let dst_str = req
                .target_dir
                .as_deref()
                .or(req.workspace_dir.as_deref())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "필수 인자가 누락되었습니다: target_dir".to_string())?;
            let dst = Path::new(dst_str);
            if !src.is_file() {
                return Err(format!(
                    "원본 아카이브 파일을 찾을 수 없습니다: {}",
                    src.display()
                ));
            }
            let would_overwrite = ensure_unpack_overwrite_allowed(dst, req.overwrite)?;
            if req.dry_run {
                return Ok(json!({
                    "dry_run": true,
                    "action": "unpack",
                    "source_path": src.display().to_string(),
                    "target_dir": dst.display().to_string(),
                    "would_overwrite": would_overwrite,
                    "verify": req.verify
                }));
            }
            create_workspace_at(dst, would_overwrite, |dst| {
                if req.verify {
                    let (summary, _doc, rt) =
                        unpack_and_verify_fast(src, dst).map_err(|e| e.to_string())?;
                    let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("roundtrip_ok".into(), Value::Bool(rt.ok));
                        obj.insert(
                            "roundtrip_drifts".into(),
                            serde_json::to_value(&rt.drifts).map_err(|e| e.to_string())?,
                        );
                        if !rt.asset_mismatches.is_empty() {
                            obj.insert(
                                "asset_mismatches".into(),
                                serde_json::to_value(&rt.asset_mismatches).map_err(|e| e.to_string())?,
                            );
                        }
                    }
                    Ok(val)
                } else {
                    let summary = unpack_to_dir(src, dst).map_err(|e| e.to_string())?;
                    serde_json::to_value(summary).map_err(|e| e.to_string())
                }
            })
        }
        "init" => {
            let dst_str = req
                .target_dir
                .as_deref()
                .or(req.workspace_dir.as_deref())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "필수 인자가 누락되었습니다: target_dir".to_string())?;
            let kind = parse_artifact_kind(req.kind.as_deref().unwrap_or("charx"))?;
            let work_name = req
                .name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("새 작품");
            let dst = Path::new(dst_str);
            let would_overwrite = ensure_unpack_overwrite_allowed(dst, req.overwrite)?;
            if req.dry_run {
                return Ok(json!({
                    "dry_run": true,
                    "action": "init",
                    "target_dir": dst.display().to_string(),
                    "kind": kind,
                    "name": work_name,
                    "would_overwrite": would_overwrite
                }));
            }
            create_workspace_at(dst, would_overwrite, |dst| {
                let doc = init_workspace(dst, kind, work_name).map_err(|e| e.to_string())?;
                serde_json::to_value(summarize(&doc)).map_err(|e| e.to_string())
            })
        }
        "uimori_list" => {
            let (base_url, token) = resolve_auth(
                req.base_url.as_deref(),
                req.access_token.as_deref(),
                req.token_env.as_deref(),
            );
            let mut items =
                list_uimori_library(&base_url, token.as_deref()).map_err(|e| e.to_string())?;
            let total_count = items.len();
            if let Some(kind_filter) = req
                .resource_kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                items.retain(|i| i.resource_kind.eq_ignore_ascii_case(kind_filter));
            }
            if let Some(q) = req.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let needle = q.to_ascii_lowercase();
                items.retain(|i| {
                    i.title.to_ascii_lowercase().contains(&needle)
                        || i.id.to_ascii_lowercase().contains(&needle)
                        || i.subtitle.to_ascii_lowercase().contains(&needle)
                });
            }
            Ok(json!({
                "base_url": base_url,
                "total_count": total_count,
                "count": items.len(),
                "items": items
            }))
        }
        "uimori_pull" => {
            let dst_str = req
                .target_dir
                .as_deref()
                .or(req.workspace_dir.as_deref())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "필수 인자가 누락되었습니다: target_dir".to_string())?;
            let target_id = req
                .target_id
                .as_deref()
                .or(req.uimori_id.as_deref())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "필수 인자가 누락되었습니다: target_id".to_string())?
                .to_string();
            let resource_kind = req
                .resource_kind
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("auto")
                .to_string();
            let (base_url, access_token) = resolve_auth(
                req.base_url.as_deref(),
                req.access_token.as_deref(),
                req.token_env.as_deref(),
            );
            let dst = Path::new(dst_str);
            let would_overwrite = ensure_unpack_overwrite_allowed(dst, req.overwrite)?;
            if req.dry_run {
                return Ok(json!({
                    "dry_run": true,
                    "action": "uimori_pull",
                    "base_url": base_url,
                    "resource_kind": resource_kind,
                    "target_id": target_id,
                    "target_dir": dst.display().to_string(),
                    "would_overwrite": would_overwrite
                }));
            }
            create_workspace_at(dst, would_overwrite, |dst| {
                let res = pull_from_uimori(
                    &UimoriPullRequest {
                        base_url,
                        access_token,
                        resource_kind,
                        target_id,
                    },
                    dst,
                )
                .map_err(|e| e.to_string())?;
                serde_json::to_value(res).map_err(|e| e.to_string())
            })
        }
        other => Err(format!("지원하지 않는 risu_unpack 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackBatchItem {
    #[serde(default)]
    pub workspace_dir: String,
    #[serde(default)]
    pub output_path: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackOpRequest {
    #[serde(default = "default_action_pack")]
    pub action: String,
    #[serde(default)]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub items: Option<Vec<PackBatchItem>>,
    #[serde(default)]
    pub workspace_dirs: Vec<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub create_chat: bool,
    #[serde(default)]
    pub create_new: bool,
    #[serde(default)]
    pub force_rehash: bool,
    #[serde(default)]
    pub keep_remote_assets: bool,
    #[serde(default)]
    pub allow_empty_assets: bool,
    #[serde(default)]
    pub content_kind: Option<String>,
    #[serde(default)]
    pub target_id: Option<String>,
    #[serde(default)]
    pub uimori_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub dry_run: bool,
}

pub fn execute_pack_op<F>(req: PackOpRequest, resolve_auth: F) -> Result<Value, String>
where
    F: FnOnce(Option<&str>, Option<&str>, Option<&str>) -> (String, Option<String>),
{
    match req.action.as_str() {
        "pack" => {
            if let Some(items) = req.items {
                if items.is_empty() {
                    return Err("items 배열이 비어 있습니다.".into());
                }
                let mut pairs = Vec::with_capacity(items.len());
                for item in items {
                    if item.workspace_dir.is_empty() {
                        return Err("items 항목에 workspace_dir이 누락되었습니다.".into());
                    }
                    if item.output_path.is_empty() {
                        return Err("items 항목에 output_path가 누락되었습니다.".into());
                    }
                    pairs.push((PathBuf::from(item.workspace_dir), PathBuf::from(item.output_path)));
                }
                let mut results = Vec::with_capacity(pairs.len());
                let mut succeeded = 0usize;
                let mut failed = 0usize;
                for (ws, dst) in pairs {
                    if req.dry_run {
                        match pack_to_bytes(&ws) {
                            Ok((_, kind, bytes)) => {
                                succeeded += 1;
                                results.push(json!({
                                    "ok": true,
                                    "dry_run": true,
                                    "kind": kind,
                                    "workspace_dir": ws.display().to_string(),
                                    "output_path": dst.display().to_string(),
                                    "byte_size": bytes.len()
                                }));
                            }
                            Err(err) => {
                                failed += 1;
                                results.push(json!({
                                    "ok": false,
                                    "dry_run": true,
                                    "workspace_dir": ws.display().to_string(),
                                    "output_path": dst.display().to_string(),
                                    "error": err.to_string()
                                }));
                            }
                        }
                        continue;
                    }
                    match pack_from_dir(&ws, &dst) {
                        Ok(report) => {
                            succeeded += 1;
                            let mut val = serde_json::to_value(&report).map_err(|e| e.to_string())?;
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("ok".into(), Value::Bool(true));
                                obj.insert("workspace_dir".into(), json!(ws.display().to_string()));
                            }
                            results.push(val);
                        }
                        Err(err) => {
                            failed += 1;
                            results.push(json!({
                                "ok": false,
                                "workspace_dir": ws.display().to_string(),
                                "output_path": dst.display().to_string(),
                                "error": err.to_string()
                            }));
                        }
                    }
                }
                Ok(json!({
                    "ok": failed == 0,
                    "dry_run": req.dry_run,
                    "count": results.len(),
                    "succeeded": succeeded,
                    "failed": failed,
                    "items": results
                }))
            } else {
                let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                let dst = Path::new(require_non_empty(req.output_path.as_deref(), "output_path")?);
                if req.dry_run {
                    let (_, kind, bytes) = pack_to_bytes(ws).map_err(|e| e.to_string())?;
                    return Ok(json!({
                        "dry_run": true,
                        "kind": kind,
                        "workspace_dir": ws.display().to_string(),
                        "output_path": dst.display().to_string(),
                        "byte_size": bytes.len()
                    }));
                }
                let out = pack_from_dir(ws, dst).map_err(|e| e.to_string())?;
                serde_json::to_value(out).map_err(|e| e.to_string())
            }
        }
        "uimori_push" => {
            let (base_url, access_token) = resolve_auth(
                req.base_url.as_deref(),
                req.access_token.as_deref(),
                req.token_env.as_deref(),
            );
            let push_req = UimoriPushRequest {
                base_url,
                access_token,
                create_chat: req.create_chat,
                create_new: req.create_new,
                force_rehash: req.force_rehash,
                keep_remote_assets: req.keep_remote_assets,
                allow_empty_assets: req.allow_empty_assets,
                content_kind: req.content_kind,
                target_id: req.target_id.or(req.uimori_id),
                expected_revision: req.expected_revision,
            };
            let batch_dirs: Vec<&str> = req
                .workspace_dirs
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !batch_dirs.is_empty() {
                if push_req
                    .target_id
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                    && batch_dirs.len() > 1
                {
                    return Err("배치 uimori_push(2개 이상 공방)에는 단일 target_id를 함께 지정할 수 없습니다.".into());
                }
                let mut results = Vec::with_capacity(batch_dirs.len());
                let mut succeeded = 0usize;
                let mut failed = 0usize;
                for dir_str in batch_dirs {
                    let ws = Path::new(dir_str);
                    if req.dry_run {
                        match preview_push_to_uimori(ws, &push_req) {
                            Ok(mut val) => {
                                succeeded += 1;
                                if let Some(obj) = val.as_object_mut() {
                                    obj.insert("ok".into(), Value::Bool(true));
                                    obj.insert("workspace_dir".into(), json!(dir_str));
                                }
                                results.push(val);
                            }
                            Err(err) => {
                                failed += 1;
                                results.push(json!({
                                    "ok": false,
                                    "dry_run": true,
                                    "workspace_dir": dir_str,
                                    "error": err.to_string()
                                }));
                            }
                        }
                        continue;
                    }
                    match push_to_uimori(ws, &push_req) {
                        Ok(report) => {
                            succeeded += 1;
                            notify_studio_workspace_changed(
                                ws,
                                &[".uifumi/uimori-link.json".to_string()],
                            );
                            let mut val = serde_json::to_value(&report).map_err(|e| e.to_string())?;
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("ok".into(), Value::Bool(true));
                                obj.insert("workspace_dir".into(), json!(dir_str));
                            }
                            results.push(val);
                        }
                        Err(err) => {
                            failed += 1;
                            results.push(json!({
                                "ok": false,
                                "workspace_dir": dir_str,
                                "error": err.to_string()
                            }));
                        }
                    }
                }
                Ok(json!({
                    "ok": failed == 0,
                    "dry_run": req.dry_run,
                    "count": results.len(),
                    "succeeded": succeeded,
                    "failed": failed,
                    "items": results
                }))
            } else {
                let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                if req.dry_run {
                    return preview_push_to_uimori(ws, &push_req).map_err(|e| e.to_string());
                }
                let out = push_to_uimori(ws, &push_req).map_err(|e| e.to_string())?;
                notify_studio_workspace_changed(ws, &[".uifumi/uimori-link.json".to_string()]);
                serde_json::to_value(out).map_err(|e| e.to_string())
            }
        }
        other => Err(format!("지원하지 않는 risu_pack 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VarRenamePair {
    #[serde(default)]
    pub old_name: String,
    #[serde(default)]
    pub new_name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefactorOpRequest {
    #[serde(default = "default_action_refactor")]
    pub action: String,
    #[serde(default)]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub old_name: Option<String>,
    #[serde(default)]
    pub new_name: Option<String>,
    #[serde(default)]
    pub renames: Option<Vec<VarRenamePair>>,
    #[serde(default)]
    pub dry_run: bool,
}

pub fn execute_refactor_op(req: RefactorOpRequest) -> Result<Value, String> {
    match req.action.as_str() {
        "rename_variable" => {
            let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
            let mut edit = crate::store::WorkspaceEdit::load(ws).map_err(|e| e.to_string())?;
            let doc = &mut edit.document;
            if let Some(arr) = req.renames {
                if arr.is_empty() {
                    return Err("renames 배열이 비어 있습니다.".into());
                }
                let mut items = Vec::with_capacity(arr.len());
                let mut touched: BTreeSet<String> = BTreeSet::new();
                let mut succeeded = 0usize;
                let mut failed = 0usize;
                let mut any_occurrences = 0usize;

                for item in arr {
                    if item.old_name.trim().is_empty() || item.new_name.trim().is_empty() {
                        failed += 1;
                        items.push(json!({
                            "ok": false,
                            "old_name": item.old_name,
                            "new_name": item.new_name,
                            "error": "renames 항목에 old_name과 new_name이 모두 필요합니다."
                        }));
                        continue;
                    }
                    let mut candidate = doc.clone();
                    match rename_variable_in_doc(&mut candidate, &item.old_name, &item.new_name) {
                        Ok(rep) => {
                            *doc = candidate;
                            succeeded += 1;
                            any_occurrences += rep.occurrences;
                            for f in &rep.updated_files {
                                touched.insert(f.clone());
                            }
                            let mut val = serde_json::to_value(&rep).map_err(|e| e.to_string())?;
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("ok".into(), Value::Bool(true));
                            }
                            items.push(val);
                        }
                        Err(err) => {
                            failed += 1;
                            items.push(json!({
                                "ok": false,
                                "old_name": item.old_name,
                                "new_name": item.new_name,
                                "error": err.to_string()
                            }));
                        }
                    }
                }

                if !req.dry_run && any_occurrences > 0 {
                    edit.save(ws).map_err(|e| e.to_string())?;
                    let touched_vec: Vec<String> = touched.into_iter().collect();
                    notify_studio_workspace_changed(ws, &touched_vec);
                }

                Ok(json!({
                    "ok": failed == 0,
                    "dry_run": req.dry_run,
                    "count": items.len(),
                    "succeeded": succeeded,
                    "failed": failed,
                    "total_occurrences": any_occurrences,
                    "items": items
                }))
            } else {
                let old_name = require_non_empty(req.old_name.as_deref(), "old_name")?;
                let new_name = require_non_empty(req.new_name.as_deref(), "new_name")?;
                let report =
                    rename_variable_in_doc(doc, old_name, new_name).map_err(|e| e.to_string())?;
                if !req.dry_run && report.occurrences > 0 {
                    edit.save(ws).map_err(|e| e.to_string())?;
                    notify_studio_workspace_changed(ws, &report.updated_files);
                }
                let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("dry_run".into(), Value::Bool(req.dry_run));
                }
                Ok(val)
            }
        }
        other => Err(format!("지원하지 않는 risu_refactor 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnoseOpRequest {
    #[serde(default = "default_action_diagnose")]
    pub action: String,
    #[serde(default)]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub workspace_dirs: Vec<String>,
    #[serde(default)]
    pub root_dir: Option<String>,
    #[serde(default)]
    pub archive_path: Option<String>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub include_var_refs: bool,
    #[serde(default)]
    pub var_name: Option<String>,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub summary_only: bool,
    #[serde(default)]
    pub only_issues: bool,
    #[serde(default)]
    pub left_path: Option<String>,
    #[serde(default)]
    pub right_path: Option<String>,
    #[serde(default)]
    pub uimori_id: Option<String>,
    #[serde(default)]
    pub target_id: Option<String>,
    #[serde(default)]
    pub resource_kind: Option<String>,
    #[serde(default)]
    pub all_uimori: bool,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub token_env: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default = "default_true")]
    pub run_lua: bool,
}

fn default_resolve_auth(
    base_url: Option<&str>,
    access_token: Option<&str>,
    token_env: Option<&str>,
) -> (String, Option<String>) {
    (
        crate::uimori::resolve_uimori_url(base_url),
        crate::uimori::resolve_uimori_token(access_token, token_env),
    )
}

fn inspect_single_workspace(dir: &Path) -> Result<Value, String> {
    let doc = load_workspace(dir).map_err(|e| e.to_string())?;
    let uimori_link = get_uimori_link(dir);
    let test_suites: Vec<String> = discover_test_suites(dir, None)
        .unwrap_or_default()
        .into_iter()
        .map(|p| {
            p.strip_prefix(dir)
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| p.display().to_string())
        })
        .collect();

    let (desc_file, fm_file) = match doc.kind {
        ArtifactKind::Risup => ("main-prompt.md", "jailbreak.md"),
        ArtifactKind::Charx | ArtifactKind::Risum => ("description.md", "first-message.md"),
    };
    let root_candidates: [(&str, &str); 8] = [
        (desc_file, &doc.description),
        (fm_file, &doc.first_message),
        ("global-note.md", &doc.global_note),
        ("creator-notes.md", &doc.creator_notes),
        ("example-message.md", &doc.example_message),
        ("variables.txt", &doc.variables),
        ("toggles.txt", &doc.toggles),
        ("styles/background.html", &doc.background_html),
    ];
    let mut root_files = Vec::new();
    for (rel, text) in root_candidates {
        if !text.is_empty() || dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)).is_file() {
            root_files.push(json!({
                "file_path": rel,
                "bytes": text.len(),
                "lines": if text.is_empty() { 0 } else { text.lines().count() }
            }));
        }
    }
    for json_rel in ["illustration-profiles.json", "translation-guide.json"] {
        let full = dir.join(json_rel);
        if full.is_file() {
            if let Ok(raw) = fs::read_to_string(&full) {
                root_files.push(json!({
                    "file_path": json_rel,
                    "bytes": raw.len(),
                    "lines": if raw.is_empty() { 0 } else { raw.lines().count() }
                }));
            }
        }
    }

    let greetings: Vec<Value> = doc
        .greetings
        .iter()
        .map(|g| {
            json!({
                "id": g.id,
                "title": g.title,
                "file_path": g.file_path,
                "bytes": g.content.len()
            })
        })
        .collect();
    let lorebook: Vec<Value> = doc
        .lorebook
        .iter()
        .map(|l| {
            json!({
                "id": l.id,
                "comment": l.comment,
                "mode": l.mode,
                "keys": l.keys,
                "always_active": l.always_active,
                "folder_id": l.folder_id,
                "file_path": l.file_path,
                "bytes": l.content.len()
            })
        })
        .collect();
    let lua_triggers: Vec<Value> = doc
        .lua_triggers
        .iter()
        .map(|s| {
            json!({
                "id": s.id,
                "name": s.name,
                "event": s.event,
                "trigger_id": s.trigger_id,
                "file_path": s.file_path,
                "bytes": s.content.len()
            })
        })
        .collect();
    let regex_scripts: Vec<Value> = doc
        .regex_scripts
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "comment": r.comment,
                "type": r.regex_type,
                "flag": r.flag,
                "file_path": r.file_path
            })
        })
        .collect();
    let prompts: Vec<Value> = doc
        .prompts
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "type": p.block_type,
                "role": p.role,
                "file_path": p.file_path,
                "bytes": p.text.len()
            })
        })
        .collect();

    let mut manifest_obj = serde_json::Map::new();
    manifest_obj.insert("name".into(), json!(doc.manifest.name));
    manifest_obj.insert("creator".into(), json!(doc.manifest.creator));
    manifest_obj.insert("version".into(), json!(doc.manifest.version));
    manifest_obj.insert("format_version".into(), json!(doc.manifest.format_version));
    manifest_obj.insert("tags".into(), json!(doc.manifest.tags));
    manifest_obj.insert("uimori_kind".into(), json!(doc.manifest.uimori_kind));
    manifest_obj.insert("module_id".into(), json!(doc.manifest.module_id));
    manifest_obj.insert("module_namespace".into(), json!(doc.manifest.module_namespace));
    if let Some(v) = doc.manifest.low_level_access {
        manifest_obj.insert("low_level_access".into(), json!(v));
    }
    if let Some(v) = doc.manifest.hide_icon {
        manifest_obj.insert("hide_icon".into(), json!(v));
    }
    if let Some(v) = doc.manifest.temperature {
        manifest_obj.insert("temperature".into(), json!(v));
    }
    if let Some(v) = doc.manifest.max_context {
        manifest_obj.insert("max_context".into(), json!(v));
    }
    if let Some(v) = doc.manifest.max_response {
        manifest_obj.insert("max_response".into(), json!(v));
    }
    if let Some(ref v) = doc.manifest.ai_model {
        manifest_obj.insert("ai_model".into(), json!(v));
    }

    Ok(json!({
        "workspace_dir": doc.workspace_dir,
        "kind": doc.kind,
        "manifest": Value::Object(manifest_obj),
        "counts": {
            "greetings": doc.greetings.len(),
            "lorebook_entries": doc.lorebook.iter().filter(|l| l.mode != "folder").count(),
            "lorebook_folders": doc.lorebook.iter().filter(|l| l.mode == "folder").count(),
            "lua_triggers": doc.lua_triggers.len(),
            "regex_scripts": doc.regex_scripts.len(),
            "trigger_scripts": doc.trigger_scripts.len(),
            "prompts": doc.prompts.len(),
            "assets": doc.assets.len(),
            "illustration_profiles": doc.illustration_profiles.as_ref().map(Vec::len).unwrap_or(0),
            "test_suites": test_suites.len()
        },
        "root_files": root_files,
        "greetings": greetings,
        "lorebook": lorebook,
        "lua_triggers": lua_triggers,
        "regex_scripts": regex_scripts,
        "prompts": prompts,
        "test_suites": test_suites,
        "has_illustration_profiles": doc.illustration_profiles.is_some(),
        "has_translation_guide": doc.translation_guide.is_some(),
        "uimori_link": uimori_link
    }))
}

fn audit_single_workspace(
    label: &str,
    dir: &Path,
    message: &str,
    run_lua: bool,
    warning_limit: usize,
) -> Value {
    let doctor_res = verify_workspace_roundtrip(dir);
    let diag_res = diagnose_workspace(dir);
    let sim_req = SimulateRequest {
        message: message.to_string(),
        run_lua,
        ..Default::default()
    };
    let sim_res = simulate_workspace(dir, &sim_req);
    let tests_dir = dir.join(".uifumi").join("tests");
    let tests_res = if tests_dir.is_dir() {
        Some(run_workspace_tests(dir, None, None))
    } else {
        None
    };

    let (
        doctor_ok,
        drift_count,
        asset_mismatch_count,
        asset_count,
        drifts,
        asset_mismatches,
        doctor_err,
    ) = match doctor_res {
        Ok(rep) => (
            rep.ok,
            rep.drifts.len(),
            rep.asset_mismatches.len(),
            rep.asset_count,
            rep.drifts,
            rep.asset_mismatches,
            None,
        ),
        Err(e) => (false, 0, 0, 0, Vec::new(), Vec::new(), Some(e.to_string())),
    };

    let (
        diagnose_ok,
        error_count,
        warning_count,
        error_findings,
        warning_findings,
        warnings_truncated,
        diag_err,
    ) = match diag_res {
        Ok(rep) => {
            let mut errs = Vec::new();
            let mut warns = Vec::new();
            let mut warns_trunc = false;
            for f in rep.findings {
                match f.severity {
                    Severity::Error => {
                        if let Ok(v) = serde_json::to_value(f) {
                            errs.push(v);
                        }
                    }
                    Severity::Warning => {
                        if warns.len() < warning_limit {
                            if let Ok(v) = serde_json::to_value(f) {
                                warns.push(v);
                            }
                        } else {
                            warns_trunc = true;
                        }
                    }
                    Severity::Info => {}
                }
            }
            (
                rep.ok,
                rep.error_count,
                rep.warning_count,
                errs,
                warns,
                warns_trunc,
                None,
            )
        }
        Err(e) => (false, 1, 0, Vec::new(), Vec::new(), false, Some(e.to_string())),
    };

    let (
        sim_ok,
        active_lore_count,
        prompt_block_count,
        compiled_message_count,
        unexpanded_cbs,
        raw_decorator_leak_count,
        lua_error,
        sim_err,
    ) = match sim_res {
        Ok(sim) => {
            let raw_leaks = sim
                .compiled_messages
                .iter()
                .filter(|m| m.content.lines().any(|l| l.trim_start().starts_with("@@")))
                .count();
            let ok = sim.lua_error.is_none() && raw_leaks == 0;
            (
                ok,
                sim.active_lore.len(),
                sim.prompt_blocks.len(),
                sim.compiled_messages.len(),
                sim.unexpanded_cbs,
                raw_leaks,
                sim.lua_error,
                None,
            )
        }
        Err(e) => (false, 0, 0, 0, Vec::new(), 0, None, Some(e.to_string())),
    };

    let (tests_ok, passed_scenarios, failed_scenarios, test_failures, tests_err) = match tests_res {
        None => (None, 0usize, 0usize, Vec::new(), None),
        Some(Ok(rep)) => {
            let mut fail_details = Vec::new();
            for sc in rep.scenarios.into_iter().filter(|s| !s.ok) {
                for turn in sc.turns.into_iter().filter(|t| !t.ok) {
                    fail_details.push(json!({
                        "scenario": sc.name,
                        "suite_file": sc.suite_file,
                        "turn_index": turn.turn_index,
                        "turn_name": turn.name,
                        "failures": turn.failures
                    }));
                }
            }
            (
                Some(rep.ok),
                rep.passed_scenarios,
                rep.failed_scenarios,
                fail_details,
                None,
            )
        }
        Some(Err(e)) => (Some(false), 0, 0, Vec::new(), Some(e.to_string())),
    };

    let item_ok = doctor_ok && diagnose_ok && sim_ok && tests_ok.unwrap_or(true);
    let mut obj = serde_json::Map::new();
    obj.insert("label".into(), Value::String(label.to_string()));
    obj.insert("ok".into(), Value::Bool(item_ok));
    obj.insert("doctor_ok".into(), Value::Bool(doctor_ok));
    obj.insert("drift_count".into(), json!(drift_count));
    obj.insert("asset_mismatch_count".into(), json!(asset_mismatch_count));
    obj.insert("asset_count".into(), json!(asset_count));
    if !drifts.is_empty() {
        obj.insert(
            "drifts".into(),
            serde_json::to_value(&drifts).unwrap_or_else(|_| Value::Array(Vec::new())),
        );
    }
    if !asset_mismatches.is_empty() {
        obj.insert(
            "asset_mismatches".into(),
            serde_json::to_value(&asset_mismatches).unwrap_or_else(|_| Value::Array(Vec::new())),
        );
    }
    if let Some(e) = doctor_err {
        obj.insert("doctor_error".into(), Value::String(e));
    }
    obj.insert("diagnose_ok".into(), Value::Bool(diagnose_ok));
    obj.insert("error_count".into(), json!(error_count));
    obj.insert("warning_count".into(), json!(warning_count));
    if !error_findings.is_empty() {
        obj.insert("errors".into(), Value::Array(error_findings));
    }
    if !warning_findings.is_empty() {
        obj.insert("warnings".into(), Value::Array(warning_findings));
    }
    if warnings_truncated {
        obj.insert("warnings_truncated".into(), Value::Bool(true));
    }
    if let Some(e) = diag_err {
        obj.insert("diagnose_error".into(), Value::String(e));
    }
    obj.insert("active_lore_count".into(), json!(active_lore_count));
    obj.insert("prompt_block_count".into(), json!(prompt_block_count));
    obj.insert("compiled_message_count".into(), json!(compiled_message_count));
    obj.insert("unexpanded_cbs".into(), json!(unexpanded_cbs));
    obj.insert("raw_decorator_leak_count".into(), json!(raw_decorator_leak_count));
    if let Some(e) = lua_error {
        obj.insert("lua_error".into(), Value::String(e));
    }
    if let Some(e) = sim_err {
        obj.insert("simulate_error".into(), Value::String(e));
    }
    if let Some(tok) = tests_ok {
        obj.insert("tests_ok".into(), Value::Bool(tok));
        obj.insert("passed_scenarios".into(), json!(passed_scenarios));
        obj.insert("failed_scenarios".into(), json!(failed_scenarios));
    }
    if !test_failures.is_empty() {
        obj.insert("test_failures".into(), Value::Array(test_failures));
    }
    if let Some(e) = tests_err {
        obj.insert("tests_error".into(), Value::String(e));
    }
    Value::Object(obj)
}

pub fn execute_diagnose_op(req: DiagnoseOpRequest) -> Result<Value, String> {
    execute_diagnose_op_with_auth(req, default_resolve_auth)
}

pub fn execute_diagnose_op_with_auth<F>(
    req: DiagnoseOpRequest,
    resolve_auth: F,
) -> Result<Value, String>
where
    F: FnOnce(Option<&str>, Option<&str>, Option<&str>) -> (String, Option<String>),
{
    match req.action.as_str() {
        "inspect" => {
            if let Some(dirs) =
                expand_workspace_targets(&req.workspace_dirs, req.root_dir.as_deref())?
            {
                let mut items = Vec::with_capacity(dirs.len());
                for dir in &dirs {
                    match inspect_single_workspace(dir) {
                        Ok(val) => items.push(val),
                        Err(err) => items.push(json!({
                            "workspace_dir": dir.display().to_string(),
                            "ok": false,
                            "error": err
                        })),
                    }
                }
                Ok(json!({
                    "total_workspaces": dirs.len(),
                    "items": items
                }))
            } else {
                let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                inspect_single_workspace(ws)
            }
        }
        "diagnose" => {
            let sev_filter = parse_severity_filter(req.severity.as_deref())?;
            let filter = DiagnoseOutputFilter {
                include_var_refs: req.include_var_refs,
                var_name: req.var_name.as_deref(),
                severity: sev_filter,
                section: req.section.as_deref(),
                limit: req.limit,
                offset: req.offset.unwrap_or(0),
                summary_only: req.summary_only,
            };
            if let Some(dirs) =
                expand_workspace_targets(&req.workspace_dirs, req.root_dir.as_deref())?
            {
                let results = diagnose_workspaces_parallel(&dirs);
                let mut all_ok = true;
                let mut total_errors = 0usize;
                let mut total_warnings = 0usize;
                let mut items = Vec::new();

                for (dir, res) in results {
                    match res {
                        Ok(rep) => {
                            if !rep.ok {
                                all_ok = false;
                            }
                            total_errors += rep.error_count;
                            total_warnings += rep.warning_count;
                            let has_issue =
                                rep.error_count > 0 || rep.warning_count > 0 || !rep.ok;
                            if !req.only_issues || has_issue || filter.var_name.is_some() {
                                let mut entry = format_diagnosis_payload_filtered(rep, &filter)?;
                                if let Some(obj) = entry.as_object_mut() {
                                    obj.insert(
                                        "workspace_dir".into(),
                                        Value::String(dir.display().to_string()),
                                    );
                                }
                                items.push(entry);
                            }
                        }
                        Err(err) => {
                            all_ok = false;
                            total_errors += 1;
                            items.push(json!({
                                "workspace_dir": dir.display().to_string(),
                                "ok": false,
                                "error": err.to_string()
                            }));
                        }
                    }
                }

                Ok(json!({
                    "ok": all_ok,
                    "total_workspaces": dirs.len(),
                    "total_errors": total_errors,
                    "total_warnings": total_warnings,
                    "items": items
                }))
            } else {
                let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                let out = diagnose_workspace(ws).map_err(|e| e.to_string())?;
                format_diagnosis_payload_filtered(out, &filter)
            }
        }
        "roundtrip" => {
            let raw_targets: Vec<PathBuf> = req
                .targets
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            let batch_targets = if !raw_targets.is_empty() {
                Some(raw_targets)
            } else {
                expand_workspace_targets(&req.workspace_dirs, req.root_dir.as_deref())?
            };

            if let Some(targets) = batch_targets {
                let results = verify_targets_roundtrip_parallel(&targets);
                let mut all_ok = true;
                let mut passed = 0usize;
                let mut items = Vec::new();

                for (target, res) in results {
                    match res {
                        Ok(rep) => {
                            if rep.ok {
                                passed += 1;
                            } else {
                                all_ok = false;
                            }
                            if !req.only_issues || !rep.ok {
                                items.push(serde_json::to_value(rep).map_err(|e| e.to_string())?);
                            }
                        }
                        Err(err) => {
                            all_ok = false;
                            items.push(json!({
                                "ok": false,
                                "source_label": target.display().to_string(),
                                "error": err.to_string()
                            }));
                        }
                    }
                }

                Ok(json!({
                    "ok": all_ok,
                    "total_targets": targets.len(),
                    "passed": passed,
                    "items": items
                }))
            } else {
                let report = if let Some(ap) = req.archive_path.as_deref().filter(|s| !s.is_empty()) {
                    verify_archive_roundtrip(Path::new(ap)).map_err(|e| e.to_string())?
                } else {
                    let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                    verify_workspace_roundtrip(ws).map_err(|e| e.to_string())?
                };
                serde_json::to_value(report).map_err(|e| e.to_string())
            }
        }
        "audit" => {
            let message = req.message.as_deref().unwrap_or("Hello");
            let warning_limit = req.limit.unwrap_or(usize::MAX);
            let mut temp_guard: Option<tempfile::TempDir> = None;
            let mut audit_targets: Vec<(String, PathBuf)> = Vec::new();
            let mut pull_failures: Vec<Value> = Vec::new();
            let explicit_uimori_id = req
                .uimori_id
                .as_deref()
                .or(req.target_id.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if req.all_uimori {
                let (base_url, token) = resolve_auth(
                    req.base_url.as_deref(),
                    req.access_token.as_deref(),
                    req.token_env.as_deref(),
                );
                let lib = list_uimori_library(&base_url, token.as_deref())
                    .map_err(|e| e.to_string())?;
                let kind_filter = req
                    .resource_kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let stage = tempfile::Builder::new()
                    .prefix("uifumi_audit_")
                    .tempdir()
                    .map_err(|e| e.to_string())?;
                for (idx, item) in lib.into_iter().enumerate() {
                    if let Some(k) = kind_filter {
                        if item.resource_kind != k {
                            continue;
                        }
                    }
                    let dst = stage.path().join(format!("{:03}_{}", idx, item.id));
                    let label = format!("{} ({})", item.title, item.id);
                    match pull_from_uimori(
                        &UimoriPullRequest {
                            base_url: base_url.clone(),
                            access_token: token.clone(),
                            resource_kind: item.resource_kind,
                            target_id: item.id,
                        },
                        &dst,
                    ) {
                        Ok(_) => audit_targets.push((label, dst)),
                        Err(e) => pull_failures.push(json!({
                            "label": label,
                            "ok": false,
                            "pull_error": e.to_string()
                        })),
                    }
                }
                temp_guard = Some(stage);
            } else if let Some(uid) = explicit_uimori_id {
                let (base_url, token) = resolve_auth(
                    req.base_url.as_deref(),
                    req.access_token.as_deref(),
                    req.token_env.as_deref(),
                );
                let stage = tempfile::Builder::new()
                    .prefix("uifumi_audit_")
                    .tempdir()
                    .map_err(|e| e.to_string())?;
                let dst = stage.path().join("target");
                let rkind = req
                    .resource_kind
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("auto")
                    .to_string();
                let pulled = pull_from_uimori(
                    &UimoriPullRequest {
                        base_url,
                        access_token: token,
                        resource_kind: rkind,
                        target_id: uid.to_string(),
                    },
                    &dst,
                )
                .map_err(|e| e.to_string())?;
                let label = format!("{} ({})", pulled.title, uid);
                audit_targets.push((label, dst));
                temp_guard = Some(stage);
            } else {
                let mut explicit: Vec<String> = Vec::new();
                if let Some(ws) = req.workspace_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    explicit.push(ws.to_string());
                }
                explicit.extend(req.workspace_dirs.iter().cloned());
                explicit.extend(req.targets.iter().cloned());
                let dirs = expand_workspace_targets(&explicit, req.root_dir.as_deref())?
                    .ok_or_else(|| {
                        "감사할 공방 경로(workspace_dir/targets/root_dir) 또는 uimori_id/all_uimori를 지정해 주세요.".to_string()
                    })?;
                for d in dirs {
                    audit_targets.push((d.display().to_string(), d));
                }
            }

            let mut results = parallel_map(&audit_targets, |(label, dir)| {
                audit_single_workspace(label, dir, message, req.run_lua, warning_limit)
            });
            results.extend(pull_failures);
            drop(temp_guard);

            let total = results.len();
            let passed = results
                .iter()
                .filter(|v| v.get("ok").and_then(Value::as_bool) == Some(true))
                .count();
            let failed = total.saturating_sub(passed);
            let items: Vec<Value> = if req.only_issues {
                results
                    .into_iter()
                    .filter(|v| {
                        let ok = v.get("ok").and_then(Value::as_bool) == Some(true);
                        let warns = v.get("warning_count").and_then(Value::as_u64).unwrap_or(0);
                        let unexp = v
                            .get("unexpanded_cbs")
                            .and_then(Value::as_array)
                            .map(|a| a.len())
                            .unwrap_or(0);
                        !ok || warns > 0 || unexp > 0
                    })
                    .collect()
            } else {
                results
            };

            Ok(json!({
                "ok": failed == 0,
                "total": total,
                "passed": passed,
                "failed": failed,
                "items": items
            }))
        }
        "diff" => {
            let left = Path::new(require_non_empty(req.left_path.as_deref(), "left_path")?);
            let right = Path::new(require_non_empty(req.right_path.as_deref(), "right_path")?);
            let report = diff_targets(left, right).map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "rename_variable" => Err(
            "변수명 일괄 변경은 읽기 전용 진단 도구(risu_diagnose)에서 분리되었습니다. 대신 `risu_refactor` 도구를 사용해 주세요."
                .into(),
        ),
        other => Err(format!("지원하지 않는 진단 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulateCaseInput {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub user_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_map")]
    pub variables: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_string_map")]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    pub input_text: Option<String>,
    #[serde(default)]
    pub prompt_id: Option<String>,
    #[serde(default)]
    pub run_lua: Option<bool>,
    #[serde(default)]
    pub lua_event: Option<String>,
    #[serde(default)]
    pub chat_history: Option<Vec<SimChatMessage>>,
    #[serde(default)]
    pub persona_prompt: Option<String>,
    #[serde(default)]
    pub author_note: Option<String>,
    #[serde(default)]
    pub scan_depth: Option<usize>,
    #[serde(default)]
    pub enable_recursion: Option<bool>,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub llm_mock: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulateRegexRuleInput {
    #[serde(default)]
    pub comment: String,
    #[serde(rename = "type", default = "default_regex_type_str")]
    pub regex_type: String,
    #[serde(default)]
    pub flag: String,
    #[serde(default)]
    pub able_flag: bool,
    #[serde(rename = "in")]
    pub in_pattern: String,
    #[serde(rename = "out", default)]
    pub out_pattern: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulateOpRequest {
    #[serde(default = "default_sim_action")]
    pub action: String,
    #[serde(default)]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub message: String,
    #[serde(default = "default_sim_mode")]
    pub mode: String,
    #[serde(default = "default_user_name")]
    pub user_name: String,
    #[serde(default, deserialize_with = "deserialize_string_map")]
    pub variables: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_string_map")]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    pub input_text: Option<String>,
    #[serde(default)]
    pub prompt_id: Option<String>,
    #[serde(default = "default_true")]
    pub run_lua: bool,
    #[serde(default)]
    pub lua_event: Option<String>,
    #[serde(default)]
    pub chat_history: Vec<SimChatMessage>,
    #[serde(default)]
    pub persona_prompt: Option<String>,
    #[serde(default)]
    pub author_note: Option<String>,
    #[serde(default)]
    pub scan_depth: Option<usize>,
    #[serde(default)]
    pub enable_recursion: bool,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub llm_mock: Option<String>,
    #[serde(default)]
    pub include_all_stages: bool,
    #[serde(default)]
    pub cases: Option<Vec<SimulateCaseInput>>,
    #[serde(default)]
    pub suite_path: Option<String>,
    #[serde(default)]
    pub scenarios: Option<Vec<TestScenario>>,
    #[serde(default)]
    pub only_failures: bool,
    #[serde(default)]
    pub rule: Option<SimulateRegexRuleInput>,
    #[serde(default)]
    pub regex_file: Option<String>,
    #[serde(default)]
    pub sample_text: Option<String>,
}

pub fn execute_simulate_op(req: SimulateOpRequest) -> Result<Value, String> {
    let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
    match req.action.as_str() {
        "test" => {
            let suite = req
                .suite_path
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(Path::new);
            let mut report = run_workspace_tests(ws, suite, req.scenarios.as_deref())
                .map_err(|e| e.to_string())?;
            if report.scenario_count == 0 {
                return Err(
                    "실행할 시나리오 테스트(.uifumi/tests/*.yaml 또는 inline scenarios)를 찾지 못했습니다."
                        .into(),
                );
            }
            if req.only_failures {
                report.scenarios.retain(|s| !s.ok);
                for sc in &mut report.scenarios {
                    sc.turns.retain(|t| !t.ok);
                }
            }
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "regex" => {
            let doc = load_workspace(ws).map_err(|e| e.to_string())?;
            let sample = req
                .sample_text
                .as_deref()
                .or(req.input_text.as_deref())
                .ok_or_else(|| "필수 인자가 누락되었습니다: sample_text".to_string())?;
            let rule = if let Some(inline) = req.rule {
                RegexItem {
                    id: String::new(),
                    file_path: String::new(),
                    comment: inline.comment,
                    regex_type: inline.regex_type,
                    flag: inline.flag,
                    able_flag: inline.able_flag,
                    in_pattern: inline.in_pattern,
                    out_pattern: inline.out_pattern,
                    extra: Default::default(),
                }
            } else if let Some(rel) = req.regex_file.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let norm = rel.replace('\\', "/");
                doc.regex_scripts
                    .iter()
                    .find(|r| r.file_path == norm || r.comment == norm || r.id == norm)
                    .cloned()
                    .ok_or_else(|| format!("공방에서 정규식 규칙을 찾지 못했습니다: {rel}"))?
            } else {
                return Err("action=regex에는 rule 또는 regex_file이 필요합니다.".into());
            };
            let output = simulate_single_regex(
                &doc,
                &rule,
                sample,
                &req.user_name,
                &req.variables,
                &req.toggles,
            )?;
            Ok(json!({
                "rule_comment": rule.comment,
                "rule_type": rule.regex_type,
                "changed": output != sample,
                "output": output
            }))
        }
        "run" => {
            let base_req = SimulateRequest {
                message: req.message,
                mode: req.mode,
                user_name: req.user_name,
                variables: req.variables,
                toggles: req.toggles,
                input_text: req.input_text,
                prompt_id: req.prompt_id.filter(|s| !s.is_empty()),
                run_lua: req.run_lua,
                lua_event: req.lua_event,
                chat_history: req.chat_history,
                persona_prompt: req.persona_prompt,
                author_note: req.author_note,
                scan_depth: req.scan_depth,
                enable_recursion: req.enable_recursion,
                seed: req.seed,
                llm_mock: req.llm_mock,
            };

            if let Some(cases_arr) = req.cases {
                if cases_arr.is_empty() {
                    return Err("cases 배열이 비어 있습니다.".into());
                }
                let parsed_cases: Vec<SimulateCaseOverride> = cases_arr
                    .into_iter()
                    .map(|c| SimulateCaseOverride {
                        label: c.label,
                        message: c.message,
                        mode: c.mode,
                        user_name: c.user_name,
                        variables: c.variables,
                        toggles: c.toggles,
                        input_text: c.input_text,
                        prompt_id: c.prompt_id.filter(|s| !s.is_empty()),
                        run_lua: c.run_lua,
                        lua_event: c.lua_event,
                        chat_history: c.chat_history,
                        persona_prompt: c.persona_prompt,
                        author_note: c.author_note,
                        scan_depth: c.scan_depth,
                        enable_recursion: c.enable_recursion,
                        seed: c.seed,
                        llm_mock: c.llm_mock,
                    })
                    .collect();
                let batch = simulate_workspace_batch(ws, &base_req, &parsed_cases)
                    .map_err(|e| e.to_string())?;
                let mut out_cases = Vec::with_capacity(batch.len());
                for (label, sim_res) in batch {
                    let mut entry = format_simulate_payload(sim_res, req.include_all_stages)?;
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert("label".into(), Value::String(label));
                    }
                    out_cases.push(entry);
                }
                Ok(json!({ "case_count": out_cases.len(), "cases": out_cases }))
            } else {
                let out = simulate_workspace(ws, &base_req).map_err(|e| e.to_string())?;
                format_simulate_payload(out, req.include_all_stages)
            }
        }
        other => Err(format!("지원하지 않는 risu_simulate 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRenamePair {
    #[serde(default)]
    pub rel_path: String,
    #[serde(default)]
    pub new_name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsOpRequest {
    #[serde(default)]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub custom_block: Option<String>,
    #[serde(default)]
    pub source_paths: Vec<String>,
    #[serde(default)]
    pub items: Option<Vec<UploadedAssetBytes>>,
    #[serde(default)]
    pub subdir: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub convert_webp: bool,
    #[serde(default)]
    pub lossless: bool,
    #[serde(default)]
    pub rel_path: Option<String>,
    #[serde(default)]
    pub new_name: Option<String>,
    #[serde(default)]
    pub renames: Option<Vec<AssetRenamePair>>,
    #[serde(default)]
    pub rel_paths: Vec<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub dry_run: bool,
}

fn preview_asset_renames(
    ws: &Path,
    pairs: &[(String, String)],
) -> Result<Value, String> {
    let planned: Vec<_> = crate::assets::plan_asset_renames(ws, pairs)
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(from, to)| json!({ "from": from, "to": to }))
        .collect();
    Ok(json!({
        "dry_run": true,
        "count": planned.len(),
        "planned": planned
    }))
}

pub fn execute_assets_op(req: AssetsOpRequest) -> Result<Value, String> {
    execute_assets_op_with_media(req).map(|out| out.payload)
}

pub fn execute_assets_op_with_media(req: AssetsOpRequest) -> Result<OpCallOutput, String> {
    let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
    let action = require_non_empty(req.action.as_deref(), "action")?;

    match action {
        "list" => {
            let mut assets = list_workspace_assets(ws).map_err(|e| e.to_string())?;
            let total_count = assets.len();
            if let Some(sub_raw) = req.subdir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let sub = validate_asset_subdir(sub_raw).map_err(|e| e.to_string())?;
                let prefix = format!("assets/{sub}/");
                assets.retain(|a| a.path.starts_with(&prefix));
            }
            if let Some(q) = req.query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let needle = q.to_ascii_lowercase();
                assets.retain(|a| {
                    a.name.to_ascii_lowercase().contains(&needle)
                        || a.aliases.iter().any(|name| name.to_ascii_lowercase().contains(&needle))
                        || a.path.to_ascii_lowercase().contains(&needle)
                });
            }
            let matched_count = assets.len();
            let offset = req.offset.unwrap_or(0);
            if offset > 0 {
                if offset >= assets.len() {
                    assets.clear();
                } else {
                    assets.drain(0..offset);
                }
            }
            let mut truncated = false;
            if let Some(lim) = req.limit {
                if assets.len() > lim {
                    assets.truncate(lim);
                    truncated = true;
                }
            }
            Ok(OpCallOutput::json(json!({
                "count": assets.len(),
                "total_count": total_count,
                "matched_count": matched_count,
                "truncated": truncated,
                "assets": assets
            })))
        }
        "preview" => {
            let mode = match req.mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None | Some("thumbnail") => "thumbnail",
                Some("full") => "full",
                Some(other) => {
                    return Err(format!(
                        "지원하지 않는 preview mode입니다: '{other}' (허용: thumbnail, full)"
                    ));
                }
            };
            let load_one = |rel: &str| -> Result<(Value, Option<OpImageContent>), String> {
                let norm_rel = sanitize_rel_path(rel).map_err(|e| e.to_string())?;
                if !norm_rel.starts_with("assets/") {
                    return Err(format!("잘못된 에셋 경로입니다: {rel}"));
                }
                let full = ws.join(norm_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                let orig_bytes = fs::metadata(&full).map_err(|e| e.to_string())?.len();
                let (img_bytes, mime) = if mode == "full" {
                    read_asset_original(ws, &norm_rel).map_err(|e| e.to_string())?
                } else {
                    get_or_create_thumbnail(ws, &norm_rel).map_err(|e| e.to_string())?
                };
                let is_image = mime.starts_with("image/") && mime != "image/svg+xml";
                let meta = json!({
                    "path": norm_rel,
                    "mode": mode,
                    "mime_type": mime,
                    "original_bytes": orig_bytes,
                    "returned_bytes": img_bytes.len(),
                    "thumb_bytes": img_bytes.len(),
                    "image_attached": is_image
                });
                let image = is_image.then(|| OpImageContent {
                    data_base64: B64.encode(&img_bytes),
                    mime_type: mime.to_string(),
                });
                Ok((meta, image))
            };
            let batch_paths: Vec<String> = req
                .rel_paths
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !batch_paths.is_empty() {
                let mut items = Vec::with_capacity(batch_paths.len());
                let mut images = Vec::new();
                for rel in &batch_paths {
                    let (meta, img) = load_one(rel)?;
                    items.push(meta);
                    if let Some(im) = img {
                        images.push(im);
                    }
                }
                Ok(OpCallOutput {
                    payload: json!({
                        "mode": mode,
                        "count": items.len(),
                        "items": items
                    }),
                    images,
                })
            } else {
                let rel = require_non_empty(req.rel_path.as_deref(), "rel_path")?;
                let (payload, img) = load_one(rel)?;
                Ok(OpCallOutput {
                    payload,
                    images: img.into_iter().collect(),
                })
            }
        }
        "optimize_webp" => {
            if req.dry_run {
                let candidates =
                    preview_optimize_assets_webp(ws, req.lossless).map_err(|e| e.to_string())?;
                return Ok(OpCallOutput::json(json!({
                    "dry_run": true,
                    "lossless": req.lossless,
                    "candidate_count": candidates.len(),
                    "candidates": candidates
                })));
            }
            let report =
                optimize_assets_webp_with_options(ws, req.lossless).map_err(|e| e.to_string())?;
            let mut touched = report.updated_files.clone();
            for (old_p, new_p) in &report.renamed_paths {
                touched.push(old_p.clone());
                touched.push(new_p.clone());
            }
            if !touched.is_empty() {
                notify_studio_workspace_changed(ws, &touched);
            }
            Ok(OpCallOutput::json(
                serde_json::to_value(report).map_err(|e| e.to_string())?,
            ))
        }
        "analyze_wizard" => Ok(OpCallOutput::json(
            serde_json::to_value(analyze_asset_wizard(ws).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?,
        )),
        "apply_wizard" => {
            let target = req.target.as_deref().unwrap_or("global_note");
            if !matches!(target, "global_note" | "lorebook") {
                return Err(format!(
                    "지원하지 않는 apply_wizard 대상입니다: '{target}' (허용: global_note, lorebook)"
                ));
            }
            if req.dry_run {
                let block = if let Some(custom) = req.custom_block.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if custom.contains(ASSET_OUTPUT_START) && custom.contains(ASSET_OUTPUT_END) {
                        custom.to_string()
                    } else {
                        format!("{ASSET_OUTPUT_START}\n{custom}\n{ASSET_OUTPUT_END}")
                    }
                } else {
                    analyze_asset_wizard(ws)
                        .map_err(|e| e.to_string())?
                        .generated_block
                };
                return Ok(OpCallOutput::json(json!({
                    "dry_run": true,
                    "applied": false,
                    "target": target,
                    "block": block
                })));
            }
            let block = apply_asset_wizard(ws, target, req.custom_block.as_deref())
                .map_err(|e| e.to_string())?;
            notify_studio_workspace_changed(ws, &[]);
            Ok(OpCallOutput::json(
                json!({ "applied": true, "target": target, "block": block }),
            ))
        }
        "import" => {
            let paths: Vec<String> = req
                .source_paths
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let byte_items = req.items.unwrap_or_default();
            if paths.is_empty() && byte_items.is_empty() {
                return Err(
                    "import 액션에는 최소 1개 이상의 source_paths 또는 items(filename + data_base64)가 필요합니다."
                        .into(),
                );
            }
            let subdir = validate_asset_subdir(req.subdir.as_deref().unwrap_or("other"))
                .map_err(|e| e.to_string())?;
            if req.dry_run {
                let mut missing = Vec::new();
                for p in &paths {
                    if !Path::new(p).is_file() {
                        missing.push(p.clone());
                    }
                }
                if !missing.is_empty() {
                    return Err(format!(
                        "입고할 원본 파일을 찾을 수 없습니다: {}",
                        missing.join(", ")
                    ));
                }
                let item_names: Vec<&str> =
                    byte_items.iter().map(|i| i.filename.as_str()).collect();
                return Ok(OpCallOutput::json(json!({
                    "dry_run": true,
                    "subdir": subdir,
                    "count": paths.len() + byte_items.len(),
                    "source_paths": paths,
                    "item_filenames": item_names,
                    "convert_webp": req.convert_webp,
                    "lossless": req.lossless
                })));
            }
            let mut imported = Vec::new();
            let mut converted_webp = 0usize;
            let mut saved_bytes = 0u64;
            if !paths.is_empty() {
                let rep = import_asset_files_with_options(
                    ws,
                    &paths,
                    &subdir,
                    req.convert_webp,
                    req.lossless,
                )
                .map_err(|e| e.to_string())?;
                imported.extend(rep.imported);
                converted_webp += rep.converted_webp;
                saved_bytes += rep.saved_bytes;
            }
            if !byte_items.is_empty() {
                let rep = import_asset_bytes_with_options(
                    ws,
                    &byte_items,
                    &subdir,
                    req.convert_webp,
                    req.lossless,
                )
                .map_err(|e| e.to_string())?;
                imported.extend(rep.imported);
                converted_webp += rep.converted_webp;
                saved_bytes += rep.saved_bytes;
            }
            if !imported.is_empty() {
                notify_studio_workspace_changed(ws, &imported);
            }
            Ok(OpCallOutput::json(json!({
                "imported": imported,
                "converted_webp": converted_webp,
                "saved_bytes": saved_bytes
            })))
        }
        "rename" => {
            if let Some(arr) = req.renames {
                if arr.is_empty() {
                    return Err("renames 배열이 비어 있습니다.".into());
                }
                let mut pairs = Vec::with_capacity(arr.len());
                for item in arr {
                    if item.rel_path.is_empty() {
                        return Err("renames 항목에 rel_path가 누락되었습니다.".into());
                    }
                    if item.new_name.is_empty() {
                        return Err("renames 항목에 new_name이 누락되었습니다.".into());
                    }
                    pairs.push((item.rel_path, item.new_name));
                }
                if req.dry_run {
                    return Ok(OpCallOutput::json(preview_asset_renames(ws, &pairs)?));
                }
                let report =
                    rename_workspace_assets_batch(ws, &pairs).map_err(|e| e.to_string())?;
                let mut touched = report.updated_files.clone();
                for (o, n) in &report.renamed {
                    touched.push(o.clone());
                    touched.push(n.clone());
                }
                notify_studio_workspace_changed(ws, &touched);
                Ok(OpCallOutput::json(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            } else {
                let rel = require_non_empty(req.rel_path.as_deref(), "rel_path")?;
                let new_name = require_non_empty(req.new_name.as_deref(), "new_name")?;
                if req.dry_run {
                    return Ok(OpCallOutput::json(preview_asset_renames(
                        ws,
                        &[(rel.to_string(), new_name.to_string())],
                    )?));
                }
                let report =
                    rename_workspace_asset(ws, rel, new_name).map_err(|e| e.to_string())?;
                let mut touched = vec![rel.to_string(), report.path.clone()];
                touched.extend(report.updated_files.iter().cloned());
                notify_studio_workspace_changed(ws, &touched);
                Ok(OpCallOutput::json(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
        }
        "delete" => {
            let rel_paths: Vec<String> = req
                .rel_paths
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !rel_paths.is_empty() {
                if req.dry_run {
                    let planned = crate::assets::plan_asset_deletes(ws, &rel_paths)
                        .map_err(|e| e.to_string())?;
                    return Ok(OpCallOutput::json(json!({
                        "dry_run": true,
                        "deleted": false,
                        "count": planned.len(),
                        "paths": planned
                    })));
                }
                let deleted =
                    delete_workspace_assets_batch(ws, &rel_paths).map_err(|e| e.to_string())?;
                notify_studio_workspace_changed(ws, &deleted);
                Ok(OpCallOutput::json(
                    json!({ "deleted": true, "count": deleted.len(), "paths": deleted }),
                ))
            } else {
                let rel = require_non_empty(req.rel_path.as_deref(), "rel_path")?;
                if req.dry_run {
                    let paths = crate::assets::plan_asset_deletes(ws, &[rel.to_owned()])
                        .map_err(|e| e.to_string())?;
                    return Ok(OpCallOutput::json(json!({
                        "dry_run": true,
                        "deleted": false,
                        "path": paths[0]
                    })));
                }
                delete_workspace_asset(ws, rel).map_err(|e| e.to_string())?;
                notify_studio_workspace_changed(ws, &[rel.to_string()]);
                Ok(OpCallOutput::json(json!({ "deleted": true, "path": rel })))
            }
        }
        other => Err(format!("지원하지 않는 에셋 액션입니다: {other}")),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DanbooruOpRequest {
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub queries: Vec<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default = "default_danbooru_limit")]
    pub limit: usize,
}

pub fn execute_danbooru_op(req: DanbooruOpRequest) -> Result<Value, String> {
    let action = require_non_empty(req.action.as_deref(), "action")?;
    match action {
        "search" => {
            let queries: Vec<String> = req
                .queries
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !queries.is_empty() {
                let batch = search_tags_batch(&queries, req.category.as_deref(), req.limit);
                Ok(json!({ "count": batch.len(), "results": batch }))
            } else {
                let hits = search_tags(&req.query, req.category.as_deref(), req.limit);
                Ok(json!({
                    "query": req.query,
                    "count": hits.len(),
                    "results": hits
                }))
            }
        }
        "validate" => {
            let tags = req
                .tags
                .ok_or_else(|| "필수 인자가 누락되었습니다: tags".to_string())?;
            let results = validate_tags(&tags);
            Ok(json!({
                "count": results.len(),
                "results": results
            }))
        }
        other => Err(format!("지원하지 않는 단부루 액션입니다: {other}")),
    }
}
