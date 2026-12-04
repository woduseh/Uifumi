use crate::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset,
        delete_workspace_assets_batch, import_asset_files_with_options, list_workspace_assets,
        optimize_assets_webp_with_options, rename_workspace_asset, rename_workspace_assets_batch,
    },
    cbs::Severity,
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
    refactor::rename_workspace_variable,
    simulate::{
        simulate_workspace, simulate_workspace_batch, SimChatMessage, SimulateCaseOverride,
        SimulateRequest, SimulateResult,
    },
    store::notify_studio_workspace_changed,
    test_runner::{run_workspace_tests, TestScenario},
    uimori::{
        list_uimori_library, pull_from_uimori, push_to_uimori, UimoriPullRequest, UimoriPushRequest,
    },
    workspace::{init_workspace, pack_from_dir, summarize, unpack_to_dir, ArtifactKind},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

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

pub fn format_diagnosis_payload(
    mut report: DiagnosisReport,
    include_var_refs: bool,
    var_name_filter: Option<&str>,
) -> Result<Value, String> {
    let var_count = report.var_references.len();
    if let Some(target_var) = var_name_filter.filter(|s| !s.is_empty()) {
        report.var_references.retain(|k, _| k == target_var);
        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("var_count".into(), json!(var_count));
        }
        return Ok(val);
    }

    if include_var_refs {
        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("var_count".into(), json!(var_count));
        }
        Ok(val)
    } else {
        Ok(json!({
            "ok": report.ok,
            "error_count": report.error_count,
            "warning_count": report.warning_count,
            "var_count": var_count,
            "findings": report.findings
        }))
    }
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
}

pub fn execute_unpack_op<F>(req: UnpackOpRequest, resolve_auth: F) -> Result<Value, String>
where
    F: FnOnce(Option<&str>, Option<&str>, Option<&str>) -> (String, Option<String>),
{
    match req.action.as_str() {
        "unpack" => {
            let src = Path::new(require_non_empty(req.source_path.as_deref(), "source_path")?);
            let dst = Path::new(require_non_empty(req.target_dir.as_deref(), "target_dir")?);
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
                }
                notify_studio_workspace_changed(dst, &[]);
                Ok(val)
            } else {
                let summary = unpack_to_dir(src, dst).map_err(|e| e.to_string())?;
                notify_studio_workspace_changed(dst, &[]);
                serde_json::to_value(summary).map_err(|e| e.to_string())
            }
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
            let doc = init_workspace(Path::new(dst_str), kind, work_name)
                .map_err(|e| e.to_string())?;
            serde_json::to_value(summarize(&doc)).map_err(|e| e.to_string())
        }
        "uimori_list" => {
            let (base_url, token) = resolve_auth(
                req.base_url.as_deref(),
                req.access_token.as_deref(),
                req.token_env.as_deref(),
            );
            let items =
                list_uimori_library(&base_url, token.as_deref()).map_err(|e| e.to_string())?;
            Ok(json!({
                "base_url": base_url,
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
            let target_id = require_non_empty(req.target_id.as_deref(), "target_id")?.to_string();
            let resource_kind = req
                .resource_kind
                .unwrap_or_else(|| "content".to_string());
            let (base_url, access_token) = resolve_auth(
                req.base_url.as_deref(),
                req.access_token.as_deref(),
                req.token_env.as_deref(),
            );
            let dst = Path::new(dst_str);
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
            notify_studio_workspace_changed(dst, &[]);
            serde_json::to_value(res).map_err(|e| e.to_string())
        }
        other => Err(format!("지원하지 않는 risu_unpack 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct PackBatchItem {
    #[serde(default)]
    pub workspace_dir: String,
    #[serde(default)]
    pub output_path: String,
}

#[derive(Debug, Default, Deserialize)]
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
    pub force_rehash: bool,
    #[serde(default)]
    pub content_kind: Option<String>,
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
                let mut packed = Vec::with_capacity(pairs.len());
                for (ws, dst) in pairs {
                    packed.push(pack_from_dir(&ws, &dst).map_err(|e| e.to_string())?);
                }
                Ok(json!({ "count": packed.len(), "items": packed }))
            } else {
                let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                let dst = Path::new(require_non_empty(req.output_path.as_deref(), "output_path")?);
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
                force_rehash: req.force_rehash,
                content_kind: req.content_kind,
            };
            let batch_dirs: Vec<&str> = req
                .workspace_dirs
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !batch_dirs.is_empty() {
                let mut pushed = Vec::with_capacity(batch_dirs.len());
                for dir_str in batch_dirs {
                    pushed.push(
                        push_to_uimori(Path::new(dir_str), &push_req).map_err(|e| e.to_string())?,
                    );
                }
                Ok(json!({ "count": pushed.len(), "items": pushed }))
            } else {
                let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
                let out = push_to_uimori(ws, &push_req).map_err(|e| e.to_string())?;
                serde_json::to_value(out).map_err(|e| e.to_string())
            }
        }
        other => Err(format!("지원하지 않는 risu_pack 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct VarRenamePair {
    #[serde(default)]
    pub old_name: String,
    #[serde(default)]
    pub new_name: String,
}

#[derive(Debug, Default, Deserialize)]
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
    pub only_issues: bool,
    #[serde(default)]
    pub left_path: Option<String>,
    #[serde(default)]
    pub right_path: Option<String>,
    #[serde(default)]
    pub old_name: Option<String>,
    #[serde(default)]
    pub new_name: Option<String>,
    #[serde(default)]
    pub renames: Option<Vec<VarRenamePair>>,
    #[serde(default)]
    pub uimori_id: Option<String>,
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
    let url = base_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            std::env::var("UIMORI_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "http://127.0.0.1:4310".to_string());
    let tok = access_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            let env_name = token_env
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("UIMORI_ACCESS_TOKEN");
            std::env::var(env_name)
                .ok()
                .filter(|s| !s.trim().is_empty())
        });
    (url, tok)
}

fn audit_single_workspace(label: &str, dir: &Path, message: &str, run_lua: bool) -> Value {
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

    let (doctor_ok, drift_count, asset_mismatch_count, asset_count, drifts, doctor_err) =
        match doctor_res {
            Ok(rep) => (
                rep.ok,
                rep.drifts.len(),
                rep.asset_mismatches.len(),
                rep.asset_count,
                rep.drifts,
                None,
            ),
            Err(e) => (false, 0, 0, 0, Vec::new(), Some(e.to_string())),
        };

    let (diagnose_ok, error_count, warning_count, error_findings, diag_err) = match diag_res {
        Ok(rep) => {
            let errs: Vec<Value> = rep
                .findings
                .into_iter()
                .filter(|f| f.severity == Severity::Error)
                .filter_map(|f| serde_json::to_value(f).ok())
                .collect();
            (rep.ok, rep.error_count, rep.warning_count, errs, None)
        }
        Err(e) => (false, 1, 0, Vec::new(), Some(e.to_string())),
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

    let (tests_ok, passed_scenarios, failed_scenarios, tests_err) = match tests_res {
        None => (None, 0usize, 0usize, None),
        Some(Ok(rep)) => (
            Some(rep.ok),
            rep.passed_scenarios,
            rep.failed_scenarios,
            None,
        ),
        Some(Err(e)) => (Some(false), 0, 0, Some(e.to_string())),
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
    if let Some(e) = doctor_err {
        obj.insert("doctor_error".into(), Value::String(e));
    }
    obj.insert("diagnose_ok".into(), Value::Bool(diagnose_ok));
    obj.insert("error_count".into(), json!(error_count));
    obj.insert("warning_count".into(), json!(warning_count));
    if !error_findings.is_empty() {
        obj.insert("errors".into(), Value::Array(error_findings));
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
        "diagnose" => {
            let var_filter = req.var_name.as_deref();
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
                            if !req.only_issues || has_issue || var_filter.is_some() {
                                let mut entry = format_diagnosis_payload(
                                    rep,
                                    req.include_var_refs,
                                    var_filter,
                                )?;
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
                format_diagnosis_payload(out, req.include_var_refs, var_filter)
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
            let mut temp_guard: Option<tempfile::TempDir> = None;
            let mut audit_targets: Vec<(String, PathBuf)> = Vec::new();
            let mut pull_failures: Vec<Value> = Vec::new();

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
            } else if let Some(uid) = req.uimori_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
                    .unwrap_or("content")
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
                audit_single_workspace(label, dir, message, req.run_lua)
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
        "rename_variable" => {
            let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
            if let Some(arr) = req.renames {
                if arr.is_empty() {
                    return Err("renames 배열이 비어 있습니다.".into());
                }
                let mut reports = Vec::with_capacity(arr.len());
                let mut touched = Vec::new();
                for item in arr {
                    if item.old_name.is_empty() {
                        return Err("renames 항목에 old_name이 누락되었습니다.".into());
                    }
                    if item.new_name.is_empty() {
                        return Err("renames 항목에 new_name이 누락되었습니다.".into());
                    }
                    let rep = rename_workspace_variable(ws, &item.old_name, &item.new_name)
                        .map_err(|e| e.to_string())?;
                    touched.extend(rep.updated_files.iter().cloned());
                    reports.push(rep);
                }
                if !touched.is_empty() {
                    notify_studio_workspace_changed(ws, &touched);
                }
                Ok(json!({ "count": reports.len(), "items": reports }))
            } else {
                let old_name = require_non_empty(req.old_name.as_deref(), "old_name")?;
                let new_name = require_non_empty(req.new_name.as_deref(), "new_name")?;
                let report =
                    rename_workspace_variable(ws, old_name, new_name).map_err(|e| e.to_string())?;
                if !report.updated_files.is_empty() {
                    notify_studio_workspace_changed(ws, &report.updated_files);
                }
                serde_json::to_value(report).map_err(|e| e.to_string())
            }
        }
        other => Err(format!("지원하지 않는 진단 액션입니다: {other}")),
    }
}

#[derive(Debug, Default, Deserialize)]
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
}

#[derive(Debug, Deserialize)]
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
    #[serde(default = "default_true")]
    pub enable_recursion: bool,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub include_all_stages: bool,
    #[serde(default)]
    pub cases: Option<Vec<SimulateCaseInput>>,
    #[serde(default)]
    pub suite_path: Option<String>,
    #[serde(default)]
    pub scenarios: Option<Vec<TestScenario>>,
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
            let report = run_workspace_tests(ws, suite, req.scenarios.as_deref())
                .map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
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
pub struct AssetRenamePair {
    #[serde(default)]
    pub rel_path: String,
    #[serde(default)]
    pub new_name: String,
}

#[derive(Debug, Default, Deserialize)]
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
    pub subdir: Option<String>,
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
}

pub fn execute_assets_op(req: AssetsOpRequest) -> Result<Value, String> {
    let ws = Path::new(require_non_empty(req.workspace_dir.as_deref(), "workspace_dir")?);
    let action = require_non_empty(req.action.as_deref(), "action")?;

    match action {
        "list" => serde_json::to_value(list_workspace_assets(ws).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string()),
        "optimize_webp" => {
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
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        "analyze_wizard" => {
            serde_json::to_value(analyze_asset_wizard(ws).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())
        }
        "apply_wizard" => {
            let target = req.target.as_deref().unwrap_or("global_note");
            let block = apply_asset_wizard(ws, target, req.custom_block.as_deref())
                .map_err(|e| e.to_string())?;
            notify_studio_workspace_changed(ws, &[]);
            Ok(json!({ "applied": true, "target": target, "block": block }))
        }
        "import" => {
            let paths: Vec<String> = req
                .source_paths
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if paths.is_empty() {
                return Err("import 액션에는 최소 1개 이상의 source_paths가 필요합니다.".into());
            }
            let subdir = req.subdir.as_deref().unwrap_or("other");
            let report = import_asset_files_with_options(
                ws,
                &paths,
                subdir,
                req.convert_webp,
                req.lossless,
            )
            .map_err(|e| e.to_string())?;
            if !report.imported.is_empty() {
                notify_studio_workspace_changed(ws, &report.imported);
            }
            serde_json::to_value(report).map_err(|e| e.to_string())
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
                let report =
                    rename_workspace_assets_batch(ws, &pairs).map_err(|e| e.to_string())?;
                let mut touched = report.updated_files.clone();
                for (o, n) in &report.renamed {
                    touched.push(o.clone());
                    touched.push(n.clone());
                }
                notify_studio_workspace_changed(ws, &touched);
                serde_json::to_value(report).map_err(|e| e.to_string())
            } else {
                let rel = require_non_empty(req.rel_path.as_deref(), "rel_path")?;
                let new_name = require_non_empty(req.new_name.as_deref(), "new_name")?;
                let report =
                    rename_workspace_asset(ws, rel, new_name).map_err(|e| e.to_string())?;
                let mut touched = vec![rel.to_string(), report.path.clone()];
                touched.extend(report.updated_files.iter().cloned());
                notify_studio_workspace_changed(ws, &touched);
                serde_json::to_value(report).map_err(|e| e.to_string())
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
                let deleted =
                    delete_workspace_assets_batch(ws, &rel_paths).map_err(|e| e.to_string())?;
                notify_studio_workspace_changed(ws, &deleted);
                Ok(json!({ "deleted": true, "count": deleted.len(), "paths": deleted }))
            } else {
                let rel = require_non_empty(req.rel_path.as_deref(), "rel_path")?;
                delete_workspace_asset(ws, rel).map_err(|e| e.to_string())?;
                notify_studio_workspace_changed(ws, &[rel.to_string()]);
                Ok(json!({ "deleted": true, "path": rel }))
            }
        }
        other => Err(format!("지원하지 않는 에셋 액션입니다: {other}")),
    }
}

#[derive(Debug, Deserialize)]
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
                Ok(json!({ "results": batch }))
            } else {
                serde_json::to_value(search_tags(&req.query, req.category.as_deref(), req.limit))
                    .map_err(|e| e.to_string())
            }
        }
        "validate" => {
            let tags = req
                .tags
                .ok_or_else(|| "필수 인자가 누락되었습니다: tags".to_string())?;
            serde_json::to_value(validate_tags(&tags)).map_err(|e| e.to_string())
        }
        other => Err(format!("지원하지 않는 단부루 액션입니다: {other}")),
    }
}
