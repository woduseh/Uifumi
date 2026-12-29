use crate::{
    assets::{
        delete_workspace_asset, delete_workspace_assets_batch, import_asset_bytes_with_options,
        import_asset_files_with_options, list_workspace_assets, stage_rename, stage_webp,
        UploadedAssetBytes,
    },
    codec_charx::preflight_card_file,
    diagnose::diagnose_document,
    diff::diff_targets,
    doctor::{unpack_and_verify_fast, verify_archive_roundtrip, verify_workspace_roundtrip},
    refactor::{rename_variable_in_doc_scoped, RenameScope},
    simulate::{simulate_document, simulate_single_regex, SimulateRequest},
    store::WorkspaceStore,
    test_runner::run_document_tests,
    uimori::{
        find_linked_workspace, get_uimori_link, list_uimori_library, preview_push_to_uimori,
        pull_from_uimori, push_to_uimori, UimoriPullRequest, UimoriPushRequest,
    },
    watcher::{
        run_debouncer_loop_checked, SelfWriteTracker, DEFAULT_DEBOUNCE_MAX_WAIT,
        DEFAULT_DEBOUNCE_WINDOW,
    },
    workspace::{
        init_workspace, load_workspace, pack_from_dir, try_read_normalized_disk_file, ArtifactKind,
        RegexItem, SaveConflict, SavePolicy, WorkspaceDocument, WorkspacePatch,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{mpsc, Arc, Mutex},
};

#[derive(Debug, Clone)]
pub struct DispatchOutcome {
    pub value: Value,
    pub opened_workspace: Option<String>,
    pub self_written_paths: Vec<String>,
}

impl DispatchOutcome {
    pub fn ok(value: Value) -> Self {
        Self {
            value,
            opened_workspace: None,
            self_written_paths: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct ResolvedFilePath {
    pub kind: String,
    pub id: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PatchWorkspaceResponse {
    pub ok: bool,
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    pub conflicts: Vec<SaveConflict>,
    pub resolved_paths: Vec<ResolvedFilePath>,
}

#[derive(Default)]
pub struct StudioSession {
    store: WorkspaceStore,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UnpackParams {
    #[cfg_attr(not(test), serde(alias = "source_path"))]
    pub source_path: String,
    #[cfg_attr(not(test), serde(alias = "target_dir"))]
    pub target_dir: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InitParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    pub kind: String,
    pub name: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDirParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ReloadPathsParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "changed_paths"))]
    pub changed_paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "accept_disk_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub accept_disk_paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "skip_baseline_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub skip_baseline_paths: Vec<String>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PatchWorkspaceParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[serde(default)]
    pub patches: Vec<WorkspacePatch>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub save: bool,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "force_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub force_paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "conflict_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub conflict_paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "expected_disk"))]
    #[cfg_attr(test, ts(as = "Option<BTreeMap<String, Option<String>>>", optional))]
    pub expected_disk: BTreeMap<String, Option<String>>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SaveParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub document: Option<WorkspaceDocument>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "force_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub force_paths: Vec<String>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct PackParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[cfg_attr(not(test), serde(alias = "output_path"))]
    pub output_path: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UimoriPushParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "UimoriPushRequest"))]
    pub request: Value,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UimoriListParams {
    #[cfg_attr(not(test), serde(alias = "base_url"))]
    pub base_url: String,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "access_token"))]
    #[cfg_attr(test, ts(optional = nullable))]
    pub access_token: Option<String>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct UimoriPullParams {
    #[cfg_attr(not(test), serde(alias = "target_dir"))]
    pub target_dir: String,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "UimoriPullRequest"))]
    pub request: Value,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct FindLinkedWorkspaceParams {
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "search_roots"))]
    pub search_roots: Vec<String>,
    #[cfg_attr(not(test), serde(alias = "base_url"))]
    pub base_url: String,
    #[cfg_attr(not(test), serde(alias = "resource_kind"))]
    pub resource_kind: String,
    #[cfg_attr(not(test), serde(alias = "target_id"))]
    pub target_id: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DoctorParams {
    #[cfg_attr(not(test), serde(alias = "target_path"))]
    pub target_path: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RenameVarParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[cfg_attr(not(test), serde(alias = "old_name"))]
    pub old_name: String,
    #[cfg_attr(not(test), serde(alias = "new_name"))]
    pub new_name: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub scope: Option<RenameScope>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SimSingleRegexParams {
    #[serde(default)]
    pub rule: RegexItem,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "sample_text"))]
    pub sample_text: String,
    #[serde(default = "default_user_name")]
    #[cfg_attr(not(test), serde(alias = "user_name"))]
    #[cfg_attr(test, ts(as = "Option<String>", optional))]
    pub user_name: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional, type = "Record<string, string>"))]
    pub variables: BTreeMap<String, String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional, type = "Record<string, string>"))]
    pub toggles: BTreeMap<String, String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub document: Option<WorkspaceDocument>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    #[cfg_attr(test, ts(optional))]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<WorkspacePatch>>", optional))]
    pub patches: Vec<WorkspacePatch>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DiffParams {
    #[cfg_attr(not(test), serde(alias = "left_path"))]
    pub left_path: String,
    #[cfg_attr(not(test), serde(alias = "right_path"))]
    pub right_path: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct DiagnoseParams {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub document: Option<WorkspaceDocument>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    #[cfg_attr(test, ts(optional))]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<WorkspacePatch>>", optional))]
    pub patches: Vec<WorkspacePatch>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct SimulateParams {
    #[serde(default)]
    #[cfg_attr(
        test,
        ts(type = "Partial<SimulateRequest> & Pick<SimulateRequest, 'message' | 'mode'>")
    )]
    pub request: SimulateRequest,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub document: Option<WorkspaceDocument>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    #[cfg_attr(test, ts(optional))]
    pub workspace_dir: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<WorkspacePatch>>", optional))]
    pub patches: Vec<WorkspacePatch>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct ManageAssetsParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    pub action: String,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "source_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub source_paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "convert_webp"))]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub convert_webp: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub lossless: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub subdir: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<UploadedAssetBytes>>", optional))]
    pub items: Vec<UploadedAssetBytes>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "rel_path"))]
    #[cfg_attr(test, ts(optional))]
    pub rel_path: Option<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "rel_paths"))]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub rel_paths: Vec<String>,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "new_name"))]
    #[cfg_attr(test, ts(optional))]
    pub new_name: Option<String>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct InspectPathParams {
    pub path: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct OpenInOsParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    pub target: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct RunTestsParams {
    #[cfg_attr(not(test), serde(alias = "workspace_dir"))]
    pub workspace_dir: String,
    #[serde(default)]
    #[cfg_attr(not(test), serde(alias = "suite_path"))]
    #[cfg_attr(test, ts(optional))]
    pub suite_path: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    pub document: Option<WorkspaceDocument>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<WorkspacePatch>>", optional))]
    pub patches: Vec<WorkspacePatch>,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "cmd", content = "params", rename_all = "snake_case")]
pub enum RpcRequest {
    OpenArchiveUnpack(UnpackParams),
    InitNewWorkspace(InitParams),
    LoadWorkspace(WorkspaceDirParams),
    CloseWorkspace(WorkspaceDirParams),
    ReloadWorkspacePaths(ReloadPathsParams),
    PatchWorkspace(PatchWorkspaceParams),
    SaveWorkspace(SaveParams),
    PackWorkspace(PackParams),
    PreviewPushToUimori(UimoriPushParams),
    PushToUimori(UimoriPushParams),
    ListUimoriLibrary(UimoriListParams),
    PullFromUimori(UimoriPullParams),
    GetUimoriLink(WorkspaceDirParams),
    FindLinkedWorkspace(FindLinkedWorkspaceParams),
    DoctorTarget(DoctorParams),
    RenameVariable(RenameVarParams),
    SimulateSingleRegex(SimSingleRegexParams),
    DiffTargets(DiffParams),
    DiagnoseWorkspace(DiagnoseParams),
    SimulateWorkspace(SimulateParams),
    RunWorkspaceTests(RunTestsParams),
    ManageAssets(ManageAssetsParams),
    InspectDroppedPath(InspectPathParams),
    OpenInOs(OpenInOsParams),
}

fn default_user_name() -> String {
    "User".into()
}

fn collect_resolved_paths(doc: &WorkspaceDocument) -> Vec<ResolvedFilePath> {
    let mut out = Vec::new();
    for g in &doc.greetings {
        if !g.id.is_empty() && !g.file_path.is_empty() {
            out.push(ResolvedFilePath {
                kind: "greeting".into(),
                id: g.id.clone(),
                file_path: g.file_path.clone(),
            });
        }
    }
    for l in &doc.lorebook {
        if !l.id.is_empty() && !l.file_path.is_empty() {
            out.push(ResolvedFilePath {
                kind: "lorebook".into(),
                id: l.id.clone(),
                file_path: l.file_path.clone(),
            });
        }
    }
    for s in &doc.lua_triggers {
        if !s.id.is_empty() && !s.file_path.is_empty() {
            out.push(ResolvedFilePath {
                kind: "lua".into(),
                id: s.id.clone(),
                file_path: s.file_path.clone(),
            });
        }
    }
    for r in &doc.regex_scripts {
        if !r.id.is_empty() && !r.file_path.is_empty() {
            out.push(ResolvedFilePath {
                kind: "regex".into(),
                id: r.id.clone(),
                file_path: r.file_path.clone(),
            });
        }
    }
    for p in &doc.prompts {
        if !p.id.is_empty() && !p.file_path.is_empty() {
            out.push(ResolvedFilePath {
                kind: "prompt".into(),
                id: p.id.clone(),
                file_path: p.file_path.clone(),
            });
        }
    }
    out
}

impl StudioSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_workspace(&self, workspace_dir: &str, doc: Option<&WorkspaceDocument>) {
        self.store.register_workspace(workspace_dir, doc);
    }

    pub fn store_snapshot(&self, workspace_dir: &str, doc: &WorkspaceDocument) {
        self.store.store_loaded_doc(workspace_dir, doc, None);
    }

    pub fn is_path_within_opened_root(&self, workspace_dir: &Path, full_path: &Path) -> bool {
        self.store
            .is_path_within_opened_root(workspace_dir, full_path)
    }

    pub fn resolve_opened_asset_path(&self, full_path: &Path) -> Option<(PathBuf, String)> {
        self.store.resolve_opened_asset_path(full_path)
    }

    pub fn run_workspace_watcher(
        &self,
        workspace_dir: &str,
        rx: mpsc::Receiver<Vec<String>>,
        self_writes: Arc<Mutex<SelfWriteTracker>>,
        emit: impl FnMut(Vec<String>),
    ) {
        let root = Path::new(workspace_dir);
        let slot = self.store.slot(workspace_dir);
        run_debouncer_loop_checked(
            rx,
            self_writes,
            DEFAULT_DEBOUNCE_WINDOW,
            DEFAULT_DEBOUNCE_MAX_WAIT,
            |rel| {
                // Asset operations have no text baseline. Keep their path filter
                // without reading an entire batch of imported images again.
                if rel.starts_with("assets/") {
                    return true;
                }
                let Ok(path) = crate::codec_charx::sanitize_rel_path(rel) else {
                    return false;
                };
                let Ok(disk) = try_read_normalized_disk_file(root, &path) else {
                    return false;
                };
                let entry = slot.read().unwrap_or_else(|e| e.into_inner());
                entry
                    .as_ref()
                    .is_some_and(|entry| entry.disk_baselines.get(&path) == disk.as_ref())
            },
            emit,
        );
    }

    pub fn dispatch_with_meta(&self, cmd: &str, params: Value) -> Result<DispatchOutcome, String> {
        let req: RpcRequest = serde_json::from_value(json!({
            "cmd": cmd,
            "params": params
        }))
        .map_err(|e| format!("알 수 없는 커맨드 또는 파라미터 파싱 오류({cmd}): {e}"))?;
        self.dispatch_request(req)
    }

    pub fn dispatch_request(&self, req: RpcRequest) -> Result<DispatchOutcome, String> {
        match req {
            RpcRequest::OpenArchiveUnpack(p) => {
                let (summary, doc, rt) = self.store.with_write_lock(&p.target_dir, || {
                    unpack_and_verify_fast(Path::new(&p.source_path), Path::new(&p.target_dir))
                        .map_err(|e| e.to_string())
                })?;
                self.store.register_workspace(&p.target_dir, Some(&doc));
                let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert(
                        "roundtrip".into(),
                        serde_json::to_value(rt).unwrap_or(Value::Null),
                    );
                }
                Ok(DispatchOutcome {
                    value: val,
                    opened_workspace: Some(p.target_dir),
                    self_written_paths: Vec::new(),
                })
            }
            RpcRequest::InitNewWorkspace(p) => {
                let kind = match p.kind.as_str() {
                    "risum" => ArtifactKind::Risum,
                    "risup" => ArtifactKind::Risup,
                    _ => ArtifactKind::Charx,
                };
                let doc = self.store.with_write_lock(&p.workspace_dir, || {
                    init_workspace(Path::new(&p.workspace_dir), kind, &p.name)
                        .map_err(|e| e.to_string())
                })?;
                self.store.register_workspace(&p.workspace_dir, Some(&doc));
                Ok(DispatchOutcome {
                    value: serde_json::to_value(doc).map_err(|e| e.to_string())?,
                    opened_workspace: Some(p.workspace_dir),
                    self_written_paths: Vec::new(),
                })
            }
            RpcRequest::LoadWorkspace(p) => {
                let doc = self.store.load_into_store(&p.workspace_dir)?;
                Ok(DispatchOutcome {
                    value: serde_json::to_value(doc).map_err(|e| e.to_string())?,
                    opened_workspace: Some(p.workspace_dir),
                    self_written_paths: Vec::new(),
                })
            }
            RpcRequest::CloseWorkspace(p) => {
                self.store.close_workspace(&p.workspace_dir);
                Ok(DispatchOutcome::ok(json!({ "ok": true })))
            }
            RpcRequest::ReloadWorkspacePaths(p) => {
                let next_doc = self.store.reload_paths(
                    &p.workspace_dir,
                    p.changed_paths,
                    p.accept_disk_paths,
                    p.skip_baseline_paths,
                )?;
                Ok(DispatchOutcome {
                    value: serde_json::to_value(next_doc).map_err(|e| e.to_string())?,
                    opened_workspace: Some(p.workspace_dir),
                    self_written_paths: Vec::new(),
                })
            }
            RpcRequest::PatchWorkspace(p) => {
                let saved = self.store.apply_patches_with_policy(
                    &p.workspace_dir,
                    p.patches,
                    p.save,
                    SavePolicy {
                        force_paths: p.force_paths.into_iter().collect(),
                        conflict_paths: p.conflict_paths.into_iter().collect(),
                        expected_disk: p.expected_disk,
                    },
                )?;
                let self_written: Vec<String> = saved
                    .written
                    .iter()
                    .chain(saved.deleted.iter())
                    .cloned()
                    .collect();
                let resolved_paths = if p.save {
                    collect_resolved_paths(&saved.document)
                } else {
                    Vec::new()
                };
                let resp = PatchWorkspaceResponse {
                    ok: saved.conflicts.is_empty(),
                    written: saved.written,
                    deleted: saved.deleted,
                    conflicts: saved.conflicts,
                    resolved_paths,
                };
                Ok(DispatchOutcome {
                    value: serde_json::to_value(resp).map_err(|e| e.to_string())?,
                    opened_workspace: None,
                    self_written_paths: self_written,
                })
            }
            RpcRequest::SaveWorkspace(p) => {
                let saved =
                    self.store
                        .save_document(&p.workspace_dir, p.document, p.force_paths)?;
                let self_written: Vec<String> = saved
                    .written
                    .iter()
                    .chain(saved.deleted.iter())
                    .cloned()
                    .collect();
                Ok(DispatchOutcome {
                    value: json!({
                        "ok": saved.conflicts.is_empty(),
                        "written": saved.written,
                        "deleted": saved.deleted,
                        "conflicts": saved.conflicts,
                        "document": saved.document
                    }),
                    opened_workspace: None,
                    self_written_paths: self_written,
                })
            }
            RpcRequest::PackWorkspace(p) => self.store.with_read_lock(&p.workspace_dir, || {
                let report = pack_from_dir(Path::new(&p.workspace_dir), Path::new(&p.output_path))
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }),
            RpcRequest::PreviewPushToUimori(p) => {
                let req = parse_uimori_push_request(p.request)?;
                self.store.with_read_lock(&p.workspace_dir, || {
                    let result = preview_push_to_uimori(Path::new(&p.workspace_dir), &req)
                        .map_err(|e| e.to_string())?;
                    Ok(DispatchOutcome::ok(result))
                })
            }
            RpcRequest::PushToUimori(p) => {
                let req = parse_uimori_push_request(p.request)?;
                self.store.with_write_lock(&p.workspace_dir, || {
                    let result = push_to_uimori(Path::new(&p.workspace_dir), &req)
                        .map_err(|e| e.to_string())?;
                    Ok(DispatchOutcome::ok(
                        serde_json::to_value(result).map_err(|e| e.to_string())?,
                    ))
                })
            }
            RpcRequest::ListUimoriLibrary(p) => {
                let base_url = if p.base_url.trim().is_empty() {
                    crate::uimori::resolve_uimori_url(None)
                } else {
                    p.base_url.clone()
                };
                let resolved_token =
                    crate::uimori::resolve_uimori_token(p.access_token.as_deref(), None);
                let items = list_uimori_library(&base_url, resolved_token.as_deref())
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(items).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::PullFromUimori(p) => {
                let mut req: UimoriPullRequest = serde_json::from_value(if p.request.is_null() {
                    json!({})
                } else {
                    p.request
                })
                .map_err(|e| e.to_string())?;
                if req.base_url.trim().is_empty() {
                    req.base_url = crate::uimori::resolve_uimori_url(None);
                }
                if req
                    .access_token
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
                {
                    req.access_token = crate::uimori::resolve_uimori_token(None, None);
                }
                let (out, doc) = self.store.with_write_lock(&p.target_dir, || {
                    let out = pull_from_uimori(&req, Path::new(&p.target_dir))
                        .map_err(|e| e.to_string())?;
                    let doc = load_workspace(Path::new(&p.target_dir)).ok();
                    Ok::<_, String>((out, doc))
                })?;
                self.store.register_workspace(&p.target_dir, doc.as_ref());
                Ok(DispatchOutcome {
                    value: serde_json::to_value(out).map_err(|e| e.to_string())?,
                    opened_workspace: Some(p.target_dir),
                    self_written_paths: Vec::new(),
                })
            }
            RpcRequest::GetUimoriLink(p) => {
                let link = get_uimori_link(Path::new(&p.workspace_dir));
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(link).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::FindLinkedWorkspace(p) => {
                let roots: Vec<PathBuf> = p.search_roots.into_iter().map(PathBuf::from).collect();
                let found =
                    find_linked_workspace(&roots, &p.base_url, &p.resource_kind, &p.target_id)
                        .map(|path| path.to_string_lossy().to_string());
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(found).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::DoctorTarget(p) => {
                let path = Path::new(&p.target_path);
                let report = if path.is_dir() {
                    self.store
                        .with_read_lock(&p.target_path, || verify_workspace_roundtrip(path))
                } else {
                    verify_archive_roundtrip(path)
                }
                .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::RenameVariable(p) => {
                let scope = p.scope.unwrap_or_default();
                let (report, doc, written) =
                    self.store
                        .mutate_doc_with_cas(&p.workspace_dir, |_ws, doc| {
                            let rep =
                                rename_variable_in_doc_scoped(doc, &p.old_name, &p.new_name, scope)
                                    .map_err(|e| e.to_string())?;
                            let should_save = rep.occurrences > 0;
                            Ok((rep, should_save))
                        })?;
                let mut self_written = written;
                self_written.extend(report.updated_files.iter().cloned());
                let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                attach_document(&mut val, Some(doc));
                Ok(DispatchOutcome {
                    value: val,
                    opened_workspace: None,
                    self_written_paths: self_written,
                })
            }
            RpcRequest::SimulateSingleRegex(p) => {
                let doc = match p.document {
                    Some(d) => d,
                    None => {
                        let dir = p
                            .workspace_dir
                            .ok_or_else(|| "필수 파라미터 누락: workspaceDir".to_string())?;
                        self.store.read_document_with_patches(&dir, &p.patches)?
                    }
                };
                let out = simulate_single_regex(
                    &doc,
                    &p.rule,
                    &p.sample_text,
                    &p.user_name,
                    &p.variables,
                    &p.toggles,
                )?;
                Ok(DispatchOutcome::ok(json!({ "output": out })))
            }
            RpcRequest::DiffTargets(p) => {
                let left = Path::new(&p.left_path);
                let right = Path::new(&p.right_path);
                let mut lock_dirs = Vec::new();
                if left.is_dir() {
                    lock_dirs.push(p.left_path.as_str());
                }
                if right.is_dir() {
                    lock_dirs.push(p.right_path.as_str());
                }
                let report = self
                    .store
                    .with_read_locks(&lock_dirs, || diff_targets(left, right))
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::DiagnoseWorkspace(p) => {
                let report = match (p.document, p.workspace_dir) {
                    (Some(doc), Some(dir)) => {
                        self.store.diagnose_read_only(&dir, Some(&doc), &[])?
                    }
                    (Some(doc), None) => diagnose_document(&doc),
                    (None, Some(dir)) => self.store.diagnose_read_only(&dir, None, &p.patches)?,
                    (None, None) => {
                        return Err("필수 파라미터 누락: workspaceDir".to_string());
                    }
                };
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::SimulateWorkspace(p) => {
                let out = match p.document {
                    Some(doc) => simulate_document(&doc, &p.request),
                    None => {
                        let dir = p
                            .workspace_dir
                            .ok_or_else(|| "필수 파라미터 누락: workspaceDir".to_string())?;
                        let doc = self.store.read_document_with_patches(&dir, &p.patches)?;
                        simulate_document(&doc, &p.request)
                    }
                };
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(out).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::RunWorkspaceTests(p) => {
                let doc = match p.document {
                    Some(doc) => doc,
                    None => self
                        .store
                        .read_document_with_patches(&p.workspace_dir, &p.patches)?,
                };
                let suite = p
                    .suite_path
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(Path::new);
                let report = run_document_tests(&doc, Path::new(&p.workspace_dir), suite, None)
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            RpcRequest::ManageAssets(p) => match p.action.as_str() {
                "list" => self.store.with_read_lock(&p.workspace_dir, || {
                    Ok(DispatchOutcome::ok(
                        serde_json::to_value(
                            list_workspace_assets(Path::new(&p.workspace_dir))
                                .map_err(|e| e.to_string())?,
                        )
                        .map_err(|e| e.to_string())?,
                    ))
                }),
                "optimize_webp" => {
                    let ((report, pending), doc, mut written) =
                        self.store
                            .mutate_doc_with_cas_preflight(&p.workspace_dir, |ws, doc| {
                                let (rep, pending) = stage_webp(ws, doc, p.lossless)
                                    .map_err(|e| e.to_string())?;
                                let should_save = !rep.updated_files.is_empty();
                                Ok(((rep, pending), should_save))
                            })?;
                    pending.commit();
                    for (old_p, new_p) in &report.renamed_paths {
                        written.push(old_p.clone());
                        written.push(new_p.clone());
                    }
                    let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                    attach_document(&mut val, Some(doc));
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: None,
                        self_written_paths: written,
                    })
                }
                "import_files" => {
                    let subdir = p.subdir.as_deref().unwrap_or("other").to_string();
                    let (report, doc) = self.store.refresh_assets_only(&p.workspace_dir, |ws| {
                        import_asset_files_with_options(
                            ws,
                            &p.source_paths,
                            &subdir,
                            p.convert_webp,
                            p.lossless,
                        )
                        .map_err(|e| e.to_string())
                    })?;
                    let extra = report.imported.clone();
                    let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                    attach_document(&mut val, Some(doc));
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: None,
                        self_written_paths: extra,
                    })
                }
                "import_bytes" => {
                    let subdir = p.subdir.as_deref().unwrap_or("other").to_string();
                    let (report, doc) = self.store.refresh_assets_only(&p.workspace_dir, |ws| {
                        import_asset_bytes_with_options(
                            ws,
                            &p.items,
                            &subdir,
                            p.convert_webp,
                            p.lossless,
                        )
                        .map_err(|e| e.to_string())
                    })?;
                    let extra = report.imported.clone();
                    let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                    attach_document(&mut val, Some(doc));
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: None,
                        self_written_paths: extra,
                    })
                }
                "rename" => {
                    let rel = p
                        .rel_path
                        .ok_or_else(|| "필수 파라미터 누락: relPath".to_string())?;
                    let new_name = p
                        .new_name
                        .ok_or_else(|| "필수 파라미터 누락: newName".to_string())?;
                    let ((report, pending), doc, mut written) =
                        self.store
                            .mutate_doc_with_cas_preflight(&p.workspace_dir, |ws, doc| {
                                let (rep, pending) = stage_rename(ws, doc, &rel, &new_name)
                                    .map_err(|e| e.to_string())?;
                                let should_save = rep.occurrences > 0;
                                Ok(((rep, pending), should_save))
                            })?;
                    pending.commit();
                    written.push(rel);
                    written.push(report.path.clone());
                    let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                    attach_document(&mut val, Some(doc));
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: None,
                        self_written_paths: written,
                    })
                }
                "delete" => {
                    let rel = p
                        .rel_path
                        .ok_or_else(|| "필수 파라미터 누락: relPath".to_string())?;
                    let rel_copy = rel.clone();
                    let (_, doc) = self.store.refresh_assets_only(&p.workspace_dir, |ws| {
                        delete_workspace_asset(ws, &rel_copy).map_err(|e| e.to_string())
                    })?;
                    let mut val = json!({ "ok": true });
                    attach_document(&mut val, Some(doc));
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: None,
                        self_written_paths: vec![rel],
                    })
                }
                "delete_batch" => {
                    let paths: Vec<String> = p
                        .rel_paths
                        .into_iter()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if paths.is_empty() {
                        return Err("삭제할 에셋 경로(relPaths)가 비어 있습니다.".into());
                    }
                    let (deleted, doc) = self.store.refresh_assets_only(&p.workspace_dir, |ws| {
                        delete_workspace_assets_batch(ws, &paths).map_err(|e| e.to_string())
                    })?;
                    let mut val = json!({
                        "ok": true,
                        "count": deleted.len(),
                        "paths": deleted
                    });
                    attach_document(&mut val, Some(doc));
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: None,
                        self_written_paths: deleted,
                    })
                }
                other => Err(format!("지원하지 않는 에셋 작업입니다: {other}")),
            },
            RpcRequest::InspectDroppedPath(p) => {
                inspect_dropped_path(&p.path).map(DispatchOutcome::ok)
            }
            RpcRequest::OpenInOs(p) => {
                if p.workspace_dir.starts_with(r"\\") || p.workspace_dir.starts_with("//") {
                    return Err("네트워크(UNC) 경로는 열 수 없습니다.".into());
                }
                let dir_path = Path::new(&p.workspace_dir);
                if !self.store.is_dir_within_opened_root(dir_path) {
                    return Err("열려 있는 공방 폴더만 OS에서 열 수 있습니다.".into());
                }
                open_in_os(&p.workspace_dir, &p.target)?;
                Ok(DispatchOutcome::ok(json!({ "ok": true })))
            }
        }
    }
}

fn parse_uimori_push_request(raw: Value) -> Result<UimoriPushRequest, String> {
    let mut req: UimoriPushRequest =
        serde_json::from_value(if raw.is_null() { json!({}) } else { raw })
            .map_err(|e| e.to_string())?;
    if req.base_url.trim().is_empty() {
        req.base_url = crate::uimori::resolve_uimori_url(None);
    }
    if req
        .access_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
    {
        req.access_token = crate::uimori::resolve_uimori_token(None, None);
    }
    Ok(req)
}

fn attach_document(val: &mut Value, doc: Option<WorkspaceDocument>) {
    if let (Some(obj), Some(d)) = (val.as_object_mut(), doc) {
        obj.insert(
            "document".into(),
            serde_json::to_value(d).unwrap_or(Value::Null),
        );
    }
}

fn inspect_dropped_path(raw: &str) -> Result<Value, String> {
    let p = Path::new(raw);
    if p.is_dir() {
        let kind = if p.join("uifumi.yaml").exists() {
            "workspace"
        } else {
            "folder"
        };
        return Ok(json!({ "kind": kind, "path": raw }));
    }
    if p.is_file() {
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "charx" | "risum" | "risup")
            || preflight_card_file(p).map_err(|e| e.to_string())?
        {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace");
            let parent = p.parent().unwrap_or_else(|| Path::new("."));
            let suggested = parent.join(format!("{stem}-workspace"));
            let mut archive = json!({
                "kind": "archive",
                "path": raw,
                "suggested_target_dir": suggested.to_string_lossy().to_string()
            });
            if ext == "png" {
                archive["also_image"] = Value::Bool(true);
            }
            return Ok(archive);
        }
        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" | "mp3" | "ogg" | "mp4"
        ) {
            return Ok(json!({ "kind": "image", "path": raw }));
        }
    }
    Ok(json!({ "kind": "unknown", "path": raw }))
}

fn open_in_os(dir: &str, target: &str) -> Result<(), String> {
    let dir_path = Path::new(dir);
    if !dir_path.is_dir() {
        return Err(format!("유효한 폴더 경로가 아닙니다: {dir}"));
    }
    match target {
        "explorer" => {
            Command::new("explorer.exe")
                .arg(dir_path)
                .spawn()
                .map_err(|e| format!("탐색기 실행 실패: {e}"))?;
            Ok(())
        }
        "terminal" => {
            Command::new("wt.exe")
                .arg("-d")
                .arg(dir_path)
                .spawn()
                .or_else(|_| {
                    Command::new("powershell.exe")
                        .current_dir(dir_path)
                        .arg("-NoExit")
                        .spawn()
                })
                .map_err(|e| format!("터미널 실행 실패: {e}"))?;
            Ok(())
        }
        "antigravity" => {
            Command::new("agy")
                .arg(dir_path)
                .spawn()
                .map_err(|e| format!("Antigravity 실행 실패: {e}"))?;
            Ok(())
        }
        other => Err(format!("지원하지 않는 열기 대상입니다: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{
        init_workspace, materialize_workspace_files, LorebookItem, RootTextField,
    };
    use std::{
        fs,
        sync::{
            mpsc::{self, RecvTimeoutError},
            Arc, Barrier,
        },
        thread,
        time::Duration,
    };

    #[test]
    fn studio_session_enforces_opened_root_and_supports_in_memory_simulation() {
        let stage = tempfile::tempdir().unwrap();
        let base = stage.path();
        let ws = base.join("demo");
        let doc = init_workspace(&ws, ArtifactKind::Charx, "Demo").unwrap();
        let outside = base.join("secret.txt");
        fs::write(&outside, b"top-secret").unwrap();
        let inside = ws.join("uifumi.yaml");

        let session = StudioSession::new();
        assert!(!session.is_path_within_opened_root(&ws, &inside));

        let loaded = session
            .dispatch_with_meta(
                "load_workspace",
                json!({ "workspaceDir": ws.to_string_lossy().to_string() }),
            )
            .unwrap();
        assert!(loaded.opened_workspace.is_some());
        assert!(session.is_path_within_opened_root(&ws, &inside));
        assert!(!session.is_path_within_opened_root(&ws, &outside));

        let mut modified = doc.clone();
        modified.first_message = "Hello {{user}} from unsaved memory".into();
        let sim = session
            .dispatch_with_meta(
                "simulate_workspace",
                json!({
                    "workspaceDir": ws.to_string_lossy().to_string(),
                    "document": modified,
                    "request": { "message": "hi", "mode": "editdisplay", "user_name": "Alex" }
                }),
            )
            .unwrap();
        assert_eq!(
            sim.value
                .get("after_cbs")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "Hello Alex from unsaved memory"
        );
    }

    #[test]
    fn watcher_rechecks_same_path_edits_and_deletions_in_the_studio_save_batch() {
        let stage = tempfile::tempdir().unwrap();
        let root = stage.path();
        let ws = root.to_str().unwrap();
        let session = StudioSession::new();
        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({
                    "workspaceDir": ws, "kind": "charx", "name": "Watch"
                }),
            )
            .unwrap();
        let patch = |edits: &[(&str, &str)]| {
            let patches: Vec<_> = edits.iter().map(|(field, value)| {
                json!({"op": "set_root_field", "field": field, "value": value})
            }).collect();
            let result = session
                .dispatch_with_meta(
                    "patch_workspace",
                    json!({
                        "workspaceDir": ws, "save": true, "patches": patches,
                    }),
                )
                .unwrap();
            assert_eq!(result.value["ok"], true);
            result.self_written_paths
        };
        patch(&[("scenario", "old"), ("personality", "old")]);
        let mut recent = patch(&[
            ("description", "studio"),
            ("first_message", "saved"),
            ("variables", "hp=5\n"),
            ("scenario", ""),
            ("personality", ""),
        ]);
        assert_eq!(recent.len(), 5);
        fs::write(root.join("description.md"), "editor").unwrap();
        fs::remove_file(root.join("first-message.md")).unwrap();
        fs::write(root.join("scenario.md"), "recreated").unwrap();
        fs::write(root.join("variables.txt"), "\u{feff}hp=5\r\n").unwrap();
        fs::write(root.join("creator-notes.md"), "unrelated").unwrap();

        let tracker = Arc::new(Mutex::new(SelfWriteTracker::default()));
        // Keep the path filter active even if the CI worker is briefly suspended.
        tracker.lock().unwrap().record_recent(
            recent.clone(),
            std::time::Instant::now() + Duration::from_secs(10),
        );
        recent.push("creator-notes.md".into());
        let (tx, rx) = mpsc::channel();
        let (emitted, events) = mpsc::channel();
        tx.send(recent).unwrap();
        thread::scope(|scope| {
            scope.spawn(|| {
                session.run_workspace_watcher(ws, rx, tracker, |paths| emitted.send(paths).unwrap())
            });
            let event = events.recv_timeout(Duration::from_secs(5));
            drop(tx);
            assert_eq!(
                event.unwrap(),
                [
                    "creator-notes.md",
                    "description.md",
                    "first-message.md",
                    "scenario.md"
                ]
            );
        });
    }

    #[test]
    fn delta_patch_3way_cas_protects_external_edits_and_supports_reload_and_force() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("cas_ws");
        let ws_str = ws.to_string_lossy().to_string();
        let session = StudioSession::new();

        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_str, "kind": "charx", "name": "CasBot" }),
            )
            .unwrap();

        let add_lore = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [{
                        "op": "upsert_lorebook_item",
                        "index": 0,
                        "item": LorebookItem {
                            id: "lore_1".into(),
                            comment: "Castle".into(),
                            keys: "castle".into(),
                            insert_order: 100,
                            mode: "normal".into(),
                            position: "before_char".into(),
                            probability: 100,
                            content: "Original castle".into(),
                            ..Default::default()
                        }
                    }]
                }),
            )
            .unwrap();
        assert_eq!(add_lore.value["ok"], json!(true));
        assert!(add_lore.value["conflicts"].as_array().unwrap().is_empty());

        let fm_path = ws.join("first-message.md");
        fs::write(&fm_path, "Agent wrote this first message").unwrap();

        let cas_res = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [
                        { "op": "set_root_field", "field": "first_message", "value": "GUI local edit" },
                        { "op": "set_root_field", "field": "description", "value": "GUI safe description" }
                    ]
                }),
            )
            .unwrap();
        assert_eq!(cas_res.value["ok"], json!(false));
        assert_eq!(cas_res.value["written"], json!([]));
        let conflicts = cas_res.value["conflicts"].as_array().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0]["path"], json!("first-message.md"));
        assert_eq!(conflicts[0]["ours"], json!("GUI local edit"));
        assert_eq!(
            conflicts[0]["disk"],
            json!("Agent wrote this first message")
        );
        assert_eq!(
            fs::read_to_string(&fm_path).unwrap(),
            "Agent wrote this first message"
        );

        let forced = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [],
                    "forcePaths": ["first-message.md"]
                }),
            )
            .unwrap();
        assert_eq!(forced.value["ok"], json!(true));
        assert_eq!(fs::read_to_string(&fm_path).unwrap(), "GUI local edit");
        assert_eq!(
            fs::read_to_string(ws.join("description.md")).unwrap(),
            "GUI safe description"
        );

        let lore_path = ws.join("lorebook").join("Castle.md");
        let existing_lore = fs::read_to_string(&lore_path).unwrap();
        fs::write(
            &lore_path,
            existing_lore.replace("Original castle", "Agent revised castle {{getvar::hp}}"),
        )
        .unwrap();

        let reloaded = session
            .dispatch_with_meta(
                "reload_workspace_paths",
                json!({
                    "workspaceDir": ws_str,
                    "changedPaths": ["lorebook/Castle.md"]
                }),
            )
            .unwrap();
        let reloaded_doc: WorkspaceDocument = serde_json::from_value(reloaded.value).unwrap();
        assert!(reloaded_doc.lorebook[0]
            .content
            .contains("Agent revised castle"));

        let inc_diag = session
            .dispatch_with_meta("diagnose_workspace", json!({ "workspaceDir": ws_str }))
            .unwrap();
        let full_diag = serde_json::to_value(diagnose_document(&reloaded_doc)).unwrap();
        assert_eq!(inc_diag.value, full_diag);

        let sim = session
            .dispatch_with_meta(
                "simulate_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "patches": [{
                        "op": "set_root_field",
                        "field": RootTextField::FirstMessage,
                        "value": "Hello {{user}} delta!"
                    }],
                    "request": { "message": "", "mode": "editdisplay", "user_name": "Nia" }
                }),
            )
            .unwrap();
        assert_eq!(sim.value["after_regex"], json!("Hello Nia delta!"));

        let stored_after_sim = session
            .store
            .read_document_with_patches(&ws_str, &[])
            .unwrap();
        assert_eq!(
            stored_after_sim.first_message, "GUI local edit",
            "read-only simulate with patches must never mutate stored session document"
        );
    }

    #[test]
    fn partial_accept_disk_preserves_remaining_conflict_baseline() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("partial_cas");
        let ws_str = ws.to_string_lossy().to_string();
        let session = StudioSession::new();

        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_str, "kind": "charx", "name": "PartialCasBot" }),
            )
            .unwrap();
        session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [
                        { "op": "set_root_field", "field": "first_message", "value": "base-fm" },
                        { "op": "set_root_field", "field": "description", "value": "base-desc" }
                    ]
                }),
            )
            .unwrap();

        fs::write(ws.join("first-message.md"), "disk-fm").unwrap();
        fs::write(ws.join("description.md"), "disk-desc").unwrap();

        let cas = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [
                        { "op": "set_root_field", "field": "first_message", "value": "ours-fm" },
                        { "op": "set_root_field", "field": "description", "value": "ours-desc" }
                    ]
                }),
            )
            .unwrap();
        assert_eq!(cas.value["conflicts"].as_array().unwrap().len(), 2);

        session
            .dispatch_with_meta(
                "reload_workspace_paths",
                json!({
                    "workspaceDir": ws_str,
                    "changedPaths": ["first-message.md"],
                    "acceptDiskPaths": ["first-message.md"]
                }),
            )
            .unwrap();

        let retry = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": []
                }),
            )
            .unwrap();
        assert_eq!(retry.value["ok"], json!(false));
        let rem = retry.value["conflicts"].as_array().unwrap();
        assert_eq!(rem.len(), 1);
        assert_eq!(rem[0]["path"], json!("description.md"));
        assert_eq!(rem[0]["baseline"], json!("base-desc"));
        assert_eq!(rem[0]["ours"], json!("ours-desc"));
        assert_eq!(rem[0]["disk"], json!("disk-desc"));
        assert_eq!(
            fs::read_to_string(ws.join("description.md")).unwrap(),
            "disk-desc"
        );
    }

    #[test]
    fn refactor_and_asset_actions_preserve_in_memory_edits_and_respect_cas() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("refactor_cas");
        let ws_str = ws.to_string_lossy().to_string();
        let session = StudioSession::new();

        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_str, "kind": "charx", "name": "RefCasBot" }),
            )
            .unwrap();
        session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": false,
                    "patches": [
                        { "op": "set_root_field", "field": "variables", "value": "hp=100\n" },
                        { "op": "set_root_field", "field": "first_message", "value": "Unsaved {{getvar::hp}}" }
                    ]
                }),
            )
            .unwrap();

        let imp = session
            .dispatch_with_meta(
                "manage_assets",
                json!({
                    "workspaceDir": ws_str,
                    "action": "import_bytes",
                    "subdir": "other",
                    "items": [{ "filename": "hero.png", "data_base64": "iVBORw0KGgo=" }]
                }),
            )
            .unwrap();
        let doc_after_import: WorkspaceDocument =
            serde_json::from_value(imp.value["document"].clone()).unwrap();
        assert_eq!(doc_after_import.first_message, "Unsaved {{getvar::hp}}");
        assert_eq!(doc_after_import.assets.len(), 1);

        let ren = session
            .dispatch_with_meta(
                "rename_variable",
                json!({
                    "workspaceDir": ws_str,
                    "oldName": "hp",
                    "newName": "vitality"
                }),
            )
            .unwrap();
        let doc_after_rename: WorkspaceDocument =
            serde_json::from_value(ren.value["document"].clone()).unwrap();
        assert_eq!(
            doc_after_rename.first_message,
            "Unsaved {{getvar::vitality}}"
        );
        assert_eq!(
            fs::read_to_string(ws.join("first-message.md")).unwrap(),
            "Unsaved {{getvar::vitality}}"
        );

        fs::write(
            ws.join("first-message.md"),
            "External agent edit {{getvar::vitality}}",
        )
        .unwrap();
        let blocked = session.dispatch_with_meta(
            "rename_variable",
            json!({
                "workspaceDir": ws_str,
                "oldName": "vitality",
                "newName": "stamina"
            }),
        );
        assert!(blocked.is_err());
        assert_eq!(
            fs::read_to_string(ws.join("first-message.md")).unwrap(),
            "External agent edit {{getvar::vitality}}"
        );
    }

    #[test]
    fn concurrent_same_workspace_ops_preserve_disk_and_snapshot_consistency() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("concurrent");
        let ws_str = ws.to_string_lossy().to_string();
        let session = Arc::new(StudioSession::new());

        let init_out = session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "kind": "charx",
                    "name": "RaceBot"
                }),
            )
            .unwrap();
        let mut base_doc: WorkspaceDocument = serde_json::from_value(init_out.value).unwrap();
        base_doc.variables = "hp=100\n".into();
        base_doc.first_message = "HP: {{getvar::hp}}".into();
        let saved_out = session
            .dispatch_with_meta(
                "save_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "document": base_doc
                }),
            )
            .unwrap();
        let base_doc: WorkspaceDocument =
            serde_json::from_value(saved_out.value["document"].clone()).unwrap();

        let barrier = Arc::new(Barrier::new(4));

        let s_save = Arc::clone(&session);
        let b_save = Arc::clone(&barrier);
        let dir_save = ws_str.clone();
        let doc_save = base_doc.clone();
        let t_save = thread::spawn(move || {
            b_save.wait();
            for i in 0..12 {
                let mut next = doc_save.clone();
                next.description = format!("Description revision {i}");
                next.first_message = format!("Turn {i} {{{{getvar::hp}}}}");
                let out = s_save
                    .dispatch_with_meta(
                        "save_workspace",
                        json!({
                            "workspaceDir": dir_save,
                            "document": next
                        }),
                    )
                    .expect("concurrent save_workspace failed");
                assert_eq!(out.value.get("ok").and_then(|v| v.as_bool()), Some(true));
                let saved_doc: WorkspaceDocument =
                    serde_json::from_value(out.value["document"].clone()).unwrap();
                assert_eq!(saved_doc.manifest.name, "RaceBot");
            }
        });

        let s_rename = Arc::clone(&session);
        let b_rename = Arc::clone(&barrier);
        let dir_rename = ws_str.clone();
        let t_rename = thread::spawn(move || {
            b_rename.wait();
            for i in 0..12 {
                let (old_name, new_name) = if i % 2 == 0 {
                    ("hp", "vitality")
                } else {
                    ("vitality", "hp")
                };
                let out = s_rename
                    .dispatch_with_meta(
                        "rename_variable",
                        json!({
                            "workspaceDir": dir_rename,
                            "oldName": old_name,
                            "newName": new_name
                        }),
                    )
                    .expect("concurrent rename_variable failed");
                let doc: WorkspaceDocument =
                    serde_json::from_value(out.value["document"].clone()).unwrap();
                assert_eq!(doc.manifest.name, "RaceBot");
            }
        });

        let s_load = Arc::clone(&session);
        let b_load = Arc::clone(&barrier);
        let dir_load = ws_str.clone();
        let t_load = thread::spawn(move || {
            b_load.wait();
            for _ in 0..12 {
                let out = s_load
                    .dispatch_with_meta("load_workspace", json!({ "workspaceDir": dir_load }))
                    .expect("concurrent load_workspace failed");
                let doc: WorkspaceDocument = serde_json::from_value(out.value).unwrap();
                assert_eq!(doc.manifest.name, "RaceBot");
                assert_eq!(doc.kind, ArtifactKind::Charx);
            }
        });

        let s_asset = Arc::clone(&session);
        let b_asset = Arc::clone(&barrier);
        let dir_asset = ws_str.clone();
        let t_asset = thread::spawn(move || {
            b_asset.wait();
            for i in 0..6 {
                let imp = s_asset
                    .dispatch_with_meta(
                        "manage_assets",
                        json!({
                            "workspaceDir": dir_asset,
                            "action": "import_bytes",
                            "subdir": "other",
                            "items": [{
                                "filename": format!("sprite_{i}.png"),
                                "data_base64": "iVBORw0KGgo="
                            }]
                        }),
                    )
                    .expect("concurrent import_bytes failed");
                let rel = imp.value["imported"][0].as_str().unwrap().to_string();

                let ren = s_asset
                    .dispatch_with_meta(
                        "manage_assets",
                        json!({
                            "workspaceDir": dir_asset,
                            "action": "rename",
                            "relPath": rel,
                            "newName": format!("sprite_ren_{i}")
                        }),
                    )
                    .expect("concurrent rename asset failed");
                let renamed_rel = ren.value["path"].as_str().unwrap().to_string();

                s_asset
                    .dispatch_with_meta(
                        "manage_assets",
                        json!({
                            "workspaceDir": dir_asset,
                            "action": "delete",
                            "relPath": renamed_rel
                        }),
                    )
                    .expect("concurrent delete asset failed");
            }
        });

        t_save.join().unwrap();
        t_rename.join().unwrap();
        t_load.join().unwrap();
        t_asset.join().unwrap();

        let disk_doc = load_workspace(&ws).unwrap();
        assert_eq!(disk_doc.manifest.name, "RaceBot");
        assert_eq!(disk_doc.kind, ArtifactKind::Charx);
        assert!(disk_doc.assets.is_empty());

        let disk_snap = materialize_workspace_files(&disk_doc).unwrap();
        let cached_snap = session
            .store
            .debug_disk_baselines(&ws_str)
            .expect("workspace baseline should exist");
        assert_eq!(cached_snap, disk_snap);
    }

    #[test]
    fn per_workspace_locks_isolate_distinct_workspaces_and_recover_from_poison() {
        let stage = tempfile::tempdir().unwrap();
        let ws_a = stage.path().join("ws_a");
        let ws_b = stage.path().join("ws_b");
        let ws_a_str = ws_a.to_string_lossy().to_string();
        let ws_b_str = ws_b.to_string_lossy().to_string();
        let session = Arc::new(StudioSession::new());

        let pre_init_lock = session.store.slot(&ws_a_str);
        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_a_str, "kind": "charx", "name": "Alpha" }),
            )
            .unwrap();
        let post_init_lock = session.store.slot(&ws_a_str);
        assert!(Arc::ptr_eq(&pre_init_lock, &post_init_lock));

        let init_b = session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_b_str, "kind": "charx", "name": "Beta" }),
            )
            .unwrap();
        let mut doc_b: WorkspaceDocument = serde_json::from_value(init_b.value).unwrap();

        let guard_a_read = post_init_lock.read().unwrap();

        let (diag_tx, diag_rx) = mpsc::channel();
        let s_diag = Arc::clone(&session);
        let dir_a_diag = ws_a_str.clone();
        let t_diag = thread::spawn(move || {
            let res = s_diag
                .dispatch_with_meta("diagnose_workspace", json!({ "workspaceDir": dir_a_diag }));
            let _ = diag_tx.send(res.is_ok());
        });
        assert_eq!(diag_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        t_diag.join().unwrap();
        drop(guard_a_read);

        let guard_a = post_init_lock.write().unwrap();

        let (b_tx, b_rx) = mpsc::channel();
        let s_b = Arc::clone(&session);
        let dir_b = ws_b_str.clone();
        doc_b.first_message = "Independent save on B".into();
        let t_b = thread::spawn(move || {
            let res = s_b.dispatch_with_meta(
                "save_workspace",
                json!({ "workspaceDir": dir_b, "document": doc_b }),
            );
            let _ = b_tx.send(res.is_ok());
        });
        assert_eq!(b_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        t_b.join().unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let s_wait = Arc::clone(&session);
        let dir_a_wait = ws_a_str.clone();
        let out_charx = stage
            .path()
            .join("packed_a.charx")
            .to_string_lossy()
            .to_string();
        let t_wait = thread::spawn(move || {
            let _ = started_tx.send(());
            let res = s_wait.dispatch_with_meta(
                "pack_workspace",
                json!({ "workspaceDir": dir_a_wait, "outputPath": out_charx }),
            );
            let _ = done_tx.send(res.is_ok());
        });
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            done_rx.recv_timeout(Duration::from_millis(40)),
            Err(RecvTimeoutError::Timeout)
        );

        drop(guard_a);
        assert_eq!(done_rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        t_wait.join().unwrap();

        let poison_target = Arc::clone(&post_init_lock);
        let _ = thread::spawn(move || {
            let _g = poison_target.write().unwrap();
            panic!("intentional poison");
        })
        .join();
        assert!(post_init_lock.is_poisoned());

        let recovered = session
            .dispatch_with_meta("load_workspace", json!({ "workspaceDir": ws_a_str }))
            .expect("load_workspace should recover from poisoned workspace mutex");
        let mut recovered_doc: WorkspaceDocument = serde_json::from_value(recovered.value).unwrap();
        recovered_doc.description = "Recovered after poison".into();
        session
            .dispatch_with_meta(
                "save_workspace",
                json!({ "workspaceDir": ws_a_str, "document": recovered_doc }),
            )
            .expect("save_workspace should recover from poisoned workspace mutex");
    }

    #[test]
    fn fast_patch_save_flushes_prior_buffered_unsaved_edits() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("ws_buffered");
        let ws_str = ws.to_string_lossy().to_string();
        let session = StudioSession::new();

        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_str, "kind": "charx", "name": "BufferedBot" }),
            )
            .unwrap();

        session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "patches": [{ "op": "set_root_field", "field": "description", "value": "Buffered description edit" }],
                    "save": false
                }),
            )
            .unwrap();

        let save_res = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "patches": [{ "op": "set_root_field", "field": "first_message", "value": "Saved greeting edit" }],
                    "save": true
                }),
            )
            .unwrap();

        let written = save_res.value["written"].as_array().unwrap();
        assert!(written.iter().any(|v| v.as_str() == Some("description.md")));
        assert!(written
            .iter()
            .any(|v| v.as_str() == Some("first-message.md")));

        let reloaded = load_workspace(&ws).unwrap();
        assert_eq!(reloaded.description, "Buffered description edit");
        assert_eq!(reloaded.first_message, "Saved greeting edit");
    }

    #[test]
    fn agent_authored_frontmatter_and_bom_open_and_edit_without_false_conflict() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("agent_bom_ws");
        let ws_str = ws.to_string_lossy().to_string();
        init_workspace(&ws, ArtifactKind::Risup, "AgentPreset").unwrap();

        let prompts_dir = ws.join("prompts");
        let an_path = prompts_dir.join("authornote_slot.md");
        // UTF-8 BOM + CRLF + hand-authored key order (distinct from serde_saphyr canonical output)
        let raw_agent_file = "\u{feff}---\r\nname: 작가 노트 슬롯\r\nid: prompt_002\r\ntype: authornote\r\nrole2: user\r\ndefault_text: 기본 텍스트\r\n---\r\n";
        fs::write(&an_path, raw_agent_file.as_bytes()).unwrap();
        fs::write(
            prompts_dir.join("_order.yaml"),
            "order:\n- plain_메인_프롬프트.md\n- authornote_slot.md\n",
        )
        .unwrap();

        let session = StudioSession::new();
        let loaded_meta = session
            .dispatch_with_meta("load_workspace", json!({ "workspaceDir": ws_str }))
            .unwrap();
        let mut loaded_doc: WorkspaceDocument = serde_json::from_value(loaded_meta.value).unwrap();
        assert_eq!(loaded_doc.prompts.len(), 2);
        assert_eq!(loaded_doc.prompts[1].role2.as_deref(), Some("user"));

        let mut updated_block = loaded_doc.prompts[1].clone();
        updated_block.role2 = Some("bot".into());
        let first_edit = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [{
                        "op": "upsert_prompt_block",
                        "index": 1,
                        "item": updated_block
                    }]
                }),
            )
            .unwrap();
        assert!(
            first_edit.value["conflicts"].as_array().unwrap().is_empty(),
            "agent-authored BOM/custom-order file must not false-conflict on first GUI edit: {:?}",
            first_edit.value["conflicts"]
        );

        // Genuine concurrent external edit AFTER Studio loaded must still trigger CAS protection.
        fs::write(
            &an_path,
            "---\nid: prompt_002\ntype: authornote\nrole2: system\nname: 작가 노트 슬롯\n---\nExternal body\n",
        )
        .unwrap();
        loaded_doc.prompts[1].role2 = Some("user".into());
        let second_edit = session
            .dispatch_with_meta(
                "patch_workspace",
                json!({
                    "workspaceDir": ws_str,
                    "save": true,
                    "patches": [{
                        "op": "upsert_prompt_block",
                        "index": 1,
                        "item": loaded_doc.prompts[1]
                    }]
                }),
            )
            .unwrap();
        assert_eq!(second_edit.value["conflicts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn studio_session_supports_regex_overrides_asset_batch_delete_and_uimori_preview() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("parity_ws");
        let ws_str = ws.to_string_lossy().to_string();
        let session = StudioSession::new();

        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_str, "kind": "charx", "name": "ParityBot" }),
            )
            .unwrap();

        // 1. simulate_single_regex forwards variable/toggle overrides
        let regex_out = session
            .dispatch_with_meta(
                "simulate_single_regex",
                json!({
                    "workspaceDir": ws_str,
                    "sampleText": "HELLO",
                    "userName": "Nia",
                    "variables": { "hp": "99" },
                    "toggles": { "mode": "1" },
                    "rule": {
                        "id": "r1",
                        "file_path": "",
                        "comment": "test",
                        "type": "editdisplay",
                        "flag": "g",
                        "able_flag": true,
                        "in": "HELLO",
                        "out": "{{user}}:{{getvar::hp}}:{{getglobalvar::toggle_mode}}"
                    }
                }),
            )
            .unwrap();
        assert_eq!(regex_out.value["output"], json!("Nia:99:1"));

        // 2. manage_assets delete_batch removes multiple assets and returns refreshed document
        session
            .dispatch_with_meta(
                "manage_assets",
                json!({
                    "workspaceDir": ws_str,
                    "action": "import_bytes",
                    "subdir": "icon",
                    "items": [
                        { "filename": "a.png", "data_base64": "iVBORw0KGgo=" },
                        { "filename": "b.png", "data_base64": "iVBORw0KGgo=" },
                        { "filename": "c.png", "data_base64": "iVBORw0KGgo=" }
                    ]
                }),
            )
            .unwrap();

        let empty_err = session.dispatch_with_meta(
            "manage_assets",
            json!({
                "workspaceDir": ws_str,
                "action": "delete_batch",
                "relPaths": []
            }),
        );
        assert!(empty_err.is_err());

        let del = session
            .dispatch_with_meta(
                "manage_assets",
                json!({
                    "workspaceDir": ws_str,
                    "action": "delete_batch",
                    "relPaths": ["assets/icon/a.png", "assets/icon/b.png"]
                }),
            )
            .unwrap();
        assert_eq!(del.value["ok"], json!(true));
        assert_eq!(del.value["count"], json!(2));
        assert_eq!(del.self_written_paths.len(), 2);
        let doc_after: WorkspaceDocument =
            serde_json::from_value(del.value["document"].clone()).unwrap();
        assert_eq!(doc_after.assets.len(), 1);
        assert_eq!(doc_after.assets[0].path, "assets/icon/c.png");

        // 3. preview_push_to_uimori computes local create_new preview with content_kind
        let preview = session
            .dispatch_with_meta(
                "preview_push_to_uimori",
                json!({
                    "workspaceDir": ws_str,
                    "request": {
                        "base_url": "http://127.0.0.1:4310",
                        "create_chat": true,
                        "content_kind": "persona"
                    }
                }),
            )
            .unwrap();
        assert_eq!(preview.value["dry_run"], json!(true));
        assert_eq!(preview.value["mode"], json!("create_new"));
        assert_eq!(preview.value["content_kind"], json!("persona"));
        assert_eq!(preview.value["create_chat"], json!(false));
    }
}
