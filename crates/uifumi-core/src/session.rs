use crate::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset,
        import_asset_bytes_with_options, import_asset_files_with_options, list_workspace_assets,
        optimize_assets_webp_with_options, rename_workspace_asset, UploadedAssetBytes,
    },
    codec_charx::has_png_card_chunk,
    danbooru::search_tags,
    diagnose::{diagnose_document, diagnose_workspace},
    diff::diff_targets,
    doctor::{
        unpack_and_verify_fast, verify_archive_roundtrip, verify_workspace_roundtrip,
    },
    refactor::rename_workspace_variable,
    simulate::{simulate_document, simulate_single_regex, simulate_workspace, SimulateRequest},
    uimori::{
        find_linked_workspace, get_uimori_link, list_uimori_library, pull_from_uimori,
        push_to_uimori, UimoriPullRequest, UimoriPushRequest,
    },
    workspace::{
        init_workspace, load_workspace, materialize_workspace_files, pack_from_dir,
        save_workspace_incremental, ArtifactKind, RegexItem, WorkspaceDocument,
    },
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, RwLock},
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

#[derive(Default)]
pub struct StudioSession {
    snapshots: Mutex<HashMap<PathBuf, BTreeMap<String, Vec<u8>>>>,
    opened_roots: Mutex<HashSet<PathBuf>>,
    workspace_locks: Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnpackParams {
    #[serde(alias = "source_path")]
    source_path: String,
    #[serde(alias = "target_dir")]
    target_dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    kind: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceDirParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    document: WorkspaceDocument,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    #[serde(alias = "output_path")]
    output_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UimoriPushParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    #[serde(default)]
    request: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UimoriListParams {
    #[serde(alias = "base_url")]
    base_url: String,
    #[serde(default, alias = "access_token")]
    access_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UimoriPullParams {
    #[serde(alias = "target_dir")]
    target_dir: String,
    #[serde(default)]
    request: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FindLinkedWorkspaceParams {
    #[serde(default, alias = "search_roots")]
    search_roots: Vec<String>,
    #[serde(alias = "base_url")]
    base_url: String,
    #[serde(alias = "resource_kind")]
    resource_kind: String,
    #[serde(alias = "target_id")]
    target_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DoctorParams {
    #[serde(alias = "target_path")]
    target_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameVarParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    #[serde(alias = "old_name")]
    old_name: String,
    #[serde(alias = "new_name")]
    new_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimSingleRegexParams {
    #[serde(default)]
    rule: RegexItem,
    #[serde(default, alias = "sample_text")]
    sample_text: String,
    #[serde(default = "default_user_name", alias = "user_name")]
    user_name: String,
    #[serde(default)]
    document: Option<WorkspaceDocument>,
    #[serde(default, alias = "workspace_dir")]
    workspace_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiffParams {
    #[serde(alias = "left_path")]
    left_path: String,
    #[serde(alias = "right_path")]
    right_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiagnoseParams {
    #[serde(default)]
    document: Option<WorkspaceDocument>,
    #[serde(default, alias = "workspace_dir")]
    workspace_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimulateParams {
    #[serde(default)]
    request: SimulateRequest,
    #[serde(default)]
    document: Option<WorkspaceDocument>,
    #[serde(default, alias = "workspace_dir")]
    workspace_dir: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManageAssetsParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    action: String,
    #[serde(default)]
    target: Option<String>,
    #[serde(default, alias = "custom_block")]
    custom_block: Option<String>,
    #[serde(default, alias = "source_paths")]
    source_paths: Vec<String>,
    #[serde(default, alias = "convert_webp")]
    convert_webp: bool,
    #[serde(default)]
    lossless: bool,
    #[serde(default)]
    subdir: Option<String>,
    #[serde(default)]
    items: Vec<UploadedAssetBytes>,
    #[serde(default, alias = "rel_path")]
    rel_path: Option<String>,
    #[serde(default, alias = "new_name")]
    new_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DanbooruParams {
    #[serde(default)]
    query: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default = "default_danbooru_limit")]
    limit: usize,
}

#[derive(Deserialize)]
struct InspectPathParams {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenInOsParams {
    #[serde(alias = "workspace_dir")]
    workspace_dir: String,
    target: String,
}

fn default_user_name() -> String {
    "User".into()
}

fn default_danbooru_limit() -> usize {
    25
}

fn parse_params<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, String> {
    serde_json::from_value(params).map_err(|e| format!("파라미터 파싱 오류: {e}"))
}

impl StudioSession {
    pub fn new() -> Self {
        Self::default()
    }

    fn workspace_lock(&self, workspace_dir: &str) -> Arc<RwLock<()>> {
        let key = canonical_or_raw(Path::new(workspace_dir));
        let mut locks = self
            .workspace_locks
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            locks
                .entry(key)
                .or_insert_with(|| Arc::new(RwLock::new(()))),
        )
    }

    fn with_workspace_read<T>(&self, workspace_dir: &str, f: impl FnOnce() -> T) -> T {
        let lock = self.workspace_lock(workspace_dir);
        let _guard = lock.read().unwrap_or_else(|e| e.into_inner());
        f()
    }

    fn with_workspace_write<T>(&self, workspace_dir: &str, f: impl FnOnce() -> T) -> T {
        let lock = self.workspace_lock(workspace_dir);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        f()
    }

    fn with_workspace_reads<T>(&self, dirs: &[&str], f: impl FnOnce() -> T) -> T {
        let mut keyed: Vec<(PathBuf, Arc<RwLock<()>>)> = dirs
            .iter()
            .map(|d| (canonical_or_raw(Path::new(d)), self.workspace_lock(d)))
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        keyed.dedup_by(|a, b| a.0 == b.0);
        let guards: Vec<_> = keyed
            .iter()
            .map(|(_, lock)| lock.read().unwrap_or_else(|e| e.into_inner()))
            .collect();
        let out = f();
        drop(guards);
        out
    }

    pub fn register_workspace(&self, workspace_dir: &str, doc: Option<&WorkspaceDocument>) {
        let root = canonical_or_raw(Path::new(workspace_dir));
        self.opened_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(root);
        if let Some(d) = doc {
            self.store_snapshot(workspace_dir, d);
        }
    }

    pub fn store_snapshot(&self, workspace_dir: &str, doc: &WorkspaceDocument) {
        let key = canonical_or_raw(Path::new(workspace_dir));
        if let Ok(snap) = materialize_workspace_files(doc) {
            self.snapshots
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, snap);
        }
    }

    pub fn is_path_within_opened_root(&self, workspace_dir: &Path, full_path: &Path) -> bool {
        let Ok(ws_canon) = fs::canonicalize(workspace_dir) else {
            return false;
        };
        let Ok(full_canon) = fs::canonicalize(full_path) else {
            return false;
        };
        if !full_canon.starts_with(&ws_canon) {
            return false;
        }
        let roots = self
            .opened_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        roots
            .iter()
            .any(|root| ws_canon == *root || ws_canon.starts_with(root))
    }

    pub fn resolve_opened_asset_path(&self, full_path: &Path) -> Option<(PathBuf, String)> {
        let full_canon = fs::canonicalize(full_path).ok()?;
        let roots = self
            .opened_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for root in roots.iter() {
            if let Ok(rel) = full_canon.strip_prefix(root) {
                let norm = rel.to_string_lossy().replace('\\', "/");
                if norm.starts_with("assets/") {
                    return Some((root.clone(), norm));
                }
            }
        }
        None
    }

    fn refresh_after_disk_mutation(
        &self,
        workspace_dir: &str,
        extra_paths: Vec<String>,
    ) -> (Option<WorkspaceDocument>, Vec<String>) {
        let mut changed = extra_paths;
        let Ok(doc) = load_workspace(Path::new(workspace_dir)) else {
            return (None, changed);
        };
        let key = canonical_or_raw(Path::new(workspace_dir));
        if let Ok(next_snap) = materialize_workspace_files(&doc) {
            let mut guard = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = guard.get(&key) {
                for (k, v) in &next_snap {
                    if prev.get(k) != Some(v) {
                        changed.push(k.clone());
                    }
                }
                for k in prev.keys() {
                    if !next_snap.contains_key(k) {
                        changed.push(k.clone());
                    }
                }
            } else {
                changed.extend(next_snap.keys().cloned());
            }
            guard.insert(key, next_snap);
        }
        (Some(doc), changed)
    }

    fn outcome_with_refresh(
        &self,
        workspace_dir: &str,
        mut value: Value,
        extra_paths: Vec<String>,
    ) -> DispatchOutcome {
        let (doc, written) = self.refresh_after_disk_mutation(workspace_dir, extra_paths);
        attach_document(&mut value, doc);
        DispatchOutcome {
            value,
            opened_workspace: None,
            self_written_paths: written,
        }
    }

    pub fn dispatch_with_meta(&self, cmd: &str, params: Value) -> Result<DispatchOutcome, String> {
        match cmd {
            "open_archive_unpack" => {
                let p: UnpackParams = parse_params(params)?;
                self.with_workspace_write(&p.target_dir, || {
                    let src = Path::new(&p.source_path);
                    let dst = Path::new(&p.target_dir);
                    let (summary, doc, rt) =
                        unpack_and_verify_fast(src, dst).map_err(|e| e.to_string())?;
                    self.register_workspace(&p.target_dir, Some(&doc));
                    let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert(
                            "roundtrip".into(),
                            serde_json::to_value(rt).unwrap_or(Value::Null),
                        );
                    }
                    Ok(DispatchOutcome {
                        value: val,
                        opened_workspace: Some(p.target_dir.clone()),
                        self_written_paths: Vec::new(),
                    })
                })
            }
            "init_new_workspace" => {
                let p: InitParams = parse_params(params)?;
                let kind = match p.kind.as_str() {
                    "risum" => ArtifactKind::Risum,
                    "risup" => ArtifactKind::Risup,
                    _ => ArtifactKind::Charx,
                };
                self.with_workspace_write(&p.workspace_dir, || {
                    let doc = init_workspace(Path::new(&p.workspace_dir), kind, &p.name)
                        .map_err(|e| e.to_string())?;
                    self.register_workspace(&p.workspace_dir, Some(&doc));
                    Ok(DispatchOutcome {
                        value: serde_json::to_value(doc).map_err(|e| e.to_string())?,
                        opened_workspace: Some(p.workspace_dir.clone()),
                        self_written_paths: Vec::new(),
                    })
                })
            }
            "load_workspace" => {
                let p: WorkspaceDirParams = parse_params(params)?;
                self.with_workspace_read(&p.workspace_dir, || {
                    let doc =
                        load_workspace(Path::new(&p.workspace_dir)).map_err(|e| e.to_string())?;
                    self.register_workspace(&p.workspace_dir, Some(&doc));
                    Ok(DispatchOutcome {
                        value: serde_json::to_value(doc).map_err(|e| e.to_string())?,
                        opened_workspace: Some(p.workspace_dir.clone()),
                        self_written_paths: Vec::new(),
                    })
                })
            }
            "save_workspace" => {
                let p: SaveParams = parse_params(params)?;
                self.with_workspace_write(&p.workspace_dir, || {
                    let ws_path = Path::new(&p.workspace_dir);
                    let key = canonical_or_raw(ws_path);
                    let baseline = self
                        .snapshots
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&key)
                        .cloned();
                    let report =
                        save_workspace_incremental(ws_path, baseline.as_ref(), &p.document)
                            .map_err(|e| e.to_string())?;
                    let self_written: Vec<String> = report
                        .written
                        .iter()
                        .chain(report.deleted.iter())
                        .cloned()
                        .collect();
                    let next_key = canonical_or_raw(ws_path);
                    self.snapshots
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(next_key.clone(), report.snapshot);
                    self.opened_roots
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(next_key);
                    Ok(DispatchOutcome {
                        value: json!({
                            "ok": true,
                            "written": report.written,
                            "deleted": report.deleted,
                            "document": report.document
                        }),
                        opened_workspace: None,
                        self_written_paths: self_written,
                    })
                })
            }
            "pack_workspace" => {
                let p: PackParams = parse_params(params)?;
                self.with_workspace_read(&p.workspace_dir, || {
                    let report = pack_from_dir(Path::new(&p.workspace_dir), Path::new(&p.output_path))
                        .map_err(|e| e.to_string())?;
                    Ok(DispatchOutcome::ok(
                        serde_json::to_value(report).map_err(|e| e.to_string())?,
                    ))
                })
            }
            "push_to_uimori" => {
                let p: UimoriPushParams = parse_params(params)?;
                let req: UimoriPushRequest =
                    serde_json::from_value(if p.request.is_null() { json!({}) } else { p.request })
                        .map_err(|e| e.to_string())?;
                self.with_workspace_write(&p.workspace_dir, || {
                    let result = push_to_uimori(Path::new(&p.workspace_dir), &req)
                        .map_err(|e| e.to_string())?;
                    Ok(DispatchOutcome::ok(
                        serde_json::to_value(result).map_err(|e| e.to_string())?,
                    ))
                })
            }
            "list_uimori_library" => {
                let p: UimoriListParams = parse_params(params)?;
                let token = p.access_token.as_deref().filter(|s| !s.trim().is_empty());
                let items = list_uimori_library(&p.base_url, token).map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(items).map_err(|e| e.to_string())?,
                ))
            }
            "pull_from_uimori" => {
                let p: UimoriPullParams = parse_params(params)?;
                let req: UimoriPullRequest =
                    serde_json::from_value(if p.request.is_null() { json!({}) } else { p.request })
                        .map_err(|e| e.to_string())?;
                self.with_workspace_write(&p.target_dir, || {
                    let out = pull_from_uimori(&req, Path::new(&p.target_dir))
                        .map_err(|e| e.to_string())?;
                    let doc = load_workspace(Path::new(&p.target_dir)).ok();
                    self.register_workspace(&p.target_dir, doc.as_ref());
                    Ok(DispatchOutcome {
                        value: serde_json::to_value(out).map_err(|e| e.to_string())?,
                        opened_workspace: Some(p.target_dir.clone()),
                        self_written_paths: Vec::new(),
                    })
                })
            }
            "get_uimori_link" => {
                let p: WorkspaceDirParams = parse_params(params)?;
                let link = get_uimori_link(Path::new(&p.workspace_dir));
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(link).map_err(|e| e.to_string())?,
                ))
            }
            "find_linked_workspace" => {
                let p: FindLinkedWorkspaceParams = parse_params(params)?;
                let roots: Vec<PathBuf> = p.search_roots.into_iter().map(PathBuf::from).collect();
                let found =
                    find_linked_workspace(&roots, &p.base_url, &p.resource_kind, &p.target_id)
                        .map(|path| path.to_string_lossy().to_string());
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(found).map_err(|e| e.to_string())?,
                ))
            }
            "doctor_target" => {
                let p: DoctorParams = parse_params(params)?;
                let path = Path::new(&p.target_path);
                let report = if path.is_dir() {
                    self.with_workspace_read(&p.target_path, || verify_workspace_roundtrip(path))
                } else {
                    verify_archive_roundtrip(path)
                }
                .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "rename_variable" => {
                let p: RenameVarParams = parse_params(params)?;
                self.with_workspace_write(&p.workspace_dir, || {
                    let report = rename_workspace_variable(
                        Path::new(&p.workspace_dir),
                        &p.old_name,
                        &p.new_name,
                    )
                    .map_err(|e| e.to_string())?;
                    let extra = report.updated_files.clone();
                    let val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                    Ok(self.outcome_with_refresh(&p.workspace_dir, val, extra))
                })
            }
            "simulate_single_regex" => {
                let p: SimSingleRegexParams = parse_params(params)?;
                let doc = match p.document {
                    Some(d) => d,
                    None => {
                        let dir = p
                            .workspace_dir
                            .ok_or_else(|| "필수 파라미터 누락: workspaceDir".to_string())?;
                        self.with_workspace_read(&dir, || load_workspace(Path::new(&dir)))
                            .map_err(|e| e.to_string())?
                    }
                };
                let out = simulate_single_regex(
                    &doc,
                    &p.rule,
                    &p.sample_text,
                    &p.user_name,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                )?;
                Ok(DispatchOutcome::ok(json!({ "output": out })))
            }
            "diff_targets" => {
                let p: DiffParams = parse_params(params)?;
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
                    .with_workspace_reads(&lock_dirs, || diff_targets(left, right))
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "diagnose_workspace" => {
                let p: DiagnoseParams = parse_params(params)?;
                let report = match p.document {
                    Some(doc) => diagnose_document(&doc),
                    None => {
                        let dir = p
                            .workspace_dir
                            .ok_or_else(|| "필수 파라미터 누락: workspaceDir".to_string())?;
                        self.with_workspace_read(&dir, || diagnose_workspace(Path::new(&dir)))
                            .map_err(|e| e.to_string())?
                    }
                };
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "simulate_workspace" => {
                let p: SimulateParams = parse_params(params)?;
                let out = match p.document {
                    Some(doc) => simulate_document(&doc, &p.request),
                    None => {
                        let dir = p
                            .workspace_dir
                            .ok_or_else(|| "필수 파라미터 누락: workspaceDir".to_string())?;
                        self.with_workspace_read(&dir, || {
                            simulate_workspace(Path::new(&dir), &p.request)
                        })
                        .map_err(|e| e.to_string())?
                    }
                };
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(out).map_err(|e| e.to_string())?,
                ))
            }
            "manage_assets" => {
                let p: ManageAssetsParams = parse_params(params)?;
                let ws = Path::new(&p.workspace_dir);
                match p.action.as_str() {
                    "list" => self.with_workspace_read(&p.workspace_dir, || {
                        Ok(DispatchOutcome::ok(
                            serde_json::to_value(
                                list_workspace_assets(ws).map_err(|e| e.to_string())?,
                            )
                            .map_err(|e| e.to_string())?,
                        ))
                    }),
                    "analyze_wizard" => self.with_workspace_read(&p.workspace_dir, || {
                        Ok(DispatchOutcome::ok(
                            serde_json::to_value(
                                analyze_asset_wizard(ws).map_err(|e| e.to_string())?,
                            )
                            .map_err(|e| e.to_string())?,
                        ))
                    }),
                    "optimize_webp" => self.with_workspace_write(&p.workspace_dir, || {
                        let report = optimize_assets_webp_with_options(ws, p.lossless)
                            .map_err(|e| e.to_string())?;
                        let mut extra = report.updated_files.clone();
                        for (old_p, new_p) in &report.renamed_paths {
                            extra.push(old_p.clone());
                            extra.push(new_p.clone());
                        }
                        let val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        Ok(self.outcome_with_refresh(&p.workspace_dir, val, extra))
                    }),
                    "apply_wizard" => self.with_workspace_write(&p.workspace_dir, || {
                        let target = p.target.as_deref().unwrap_or("global_note");
                        let block = apply_asset_wizard(ws, target, p.custom_block.as_deref())
                            .map_err(|e| e.to_string())?;
                        Ok(self.outcome_with_refresh(
                            &p.workspace_dir,
                            json!({ "block": block }),
                            Vec::new(),
                        ))
                    }),
                    "import_files" => self.with_workspace_write(&p.workspace_dir, || {
                        let subdir = p.subdir.as_deref().unwrap_or("other");
                        let report = import_asset_files_with_options(
                            ws,
                            &p.source_paths,
                            subdir,
                            p.convert_webp,
                            p.lossless,
                        )
                        .map_err(|e| e.to_string())?;
                        let extra = report.imported.clone();
                        let val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        Ok(self.outcome_with_refresh(&p.workspace_dir, val, extra))
                    }),
                    "import_bytes" => self.with_workspace_write(&p.workspace_dir, || {
                        let subdir = p.subdir.as_deref().unwrap_or("other");
                        let report = import_asset_bytes_with_options(
                            ws,
                            &p.items,
                            subdir,
                            p.convert_webp,
                            p.lossless,
                        )
                        .map_err(|e| e.to_string())?;
                        let extra = report.imported.clone();
                        let val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        Ok(self.outcome_with_refresh(&p.workspace_dir, val, extra))
                    }),
                    "rename" => {
                        let rel = p
                            .rel_path
                            .ok_or_else(|| "필수 파라미터 누락: relPath".to_string())?;
                        let new_name = p
                            .new_name
                            .ok_or_else(|| "필수 파라미터 누락: newName".to_string())?;
                        self.with_workspace_write(&p.workspace_dir, || {
                            let report = rename_workspace_asset(ws, &rel, &new_name)
                                .map_err(|e| e.to_string())?;
                            let mut extra = vec![rel.clone(), report.path.clone()];
                            extra.extend(report.updated_files.iter().cloned());
                            let val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                            Ok(self.outcome_with_refresh(&p.workspace_dir, val, extra))
                        })
                    }
                    "delete" => {
                        let rel = p
                            .rel_path
                            .ok_or_else(|| "필수 파라미터 누락: relPath".to_string())?;
                        self.with_workspace_write(&p.workspace_dir, || {
                            delete_workspace_asset(ws, &rel).map_err(|e| e.to_string())?;
                            Ok(self.outcome_with_refresh(
                                &p.workspace_dir,
                                json!({ "ok": true }),
                                vec![rel.clone()],
                            ))
                        })
                    }
                    other => Err(format!("지원하지 않는 에셋 작업입니다: {other}")),
                }
            }
            "search_danbooru" => {
                let p: DanbooruParams = parse_params(params)?;
                let hits = search_tags(&p.query, p.category.as_deref(), p.limit);
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(hits).map_err(|e| e.to_string())?,
                ))
            }
            "inspect_dropped_path" => {
                let p: InspectPathParams = parse_params(params)?;
                Ok(DispatchOutcome::ok(inspect_dropped_path(&p.path)))
            }
            "open_in_os" => {
                let p: OpenInOsParams = parse_params(params)?;
                open_in_os(&p.workspace_dir, &p.target)?;
                Ok(DispatchOutcome::ok(json!({ "ok": true })))
            }
            _ => Err(format!("알 수 없는 커맨드입니다: {cmd}")),
        }
    }
}

fn attach_document(val: &mut Value, doc: Option<WorkspaceDocument>) {
    if let (Some(obj), Some(d)) = (val.as_object_mut(), doc) {
        obj.insert(
            "document".into(),
            serde_json::to_value(d).unwrap_or(Value::Null),
        );
    }
}

fn canonical_or_raw(p: &Path) -> PathBuf {
    if p.as_os_str().is_empty() {
        return p.to_path_buf();
    }
    if let Ok(canon) = fs::canonicalize(p) {
        return canon;
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(p)
    } else {
        return p.to_path_buf();
    };
    let mut normalized = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if let Ok(canon) = fs::canonicalize(&normalized) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while let Some(parent) = cur.parent() {
        let Some(name) = cur.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        if let Ok(mut canon) = fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cur = parent;
    }
    normalized
}

fn inspect_dropped_path(raw: &str) -> Value {
    let p = Path::new(raw);
    if p.is_dir() {
        if p.join("uifumi.yaml").exists() {
            return json!({ "kind": "workspace", "path": raw });
        }
        return json!({ "kind": "folder", "path": raw });
    }
    if p.is_file() {
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "charx" | "risum" | "risup" | "json") {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace");
            let parent = p.parent().unwrap_or_else(|| Path::new("."));
            let suggested = parent.join(format!("{stem}-workspace"));
            return json!({
                "kind": "archive",
                "path": raw,
                "suggested_target_dir": suggested.to_string_lossy().to_string()
            });
        }
        if ext == "png" {
            if let Ok(bytes) = fs::read(p) {
                if has_png_card_chunk(&bytes) {
                    let stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("workspace");
                    let parent = p.parent().unwrap_or_else(|| Path::new("."));
                    let suggested = parent.join(format!("{stem}-workspace"));
                    return json!({
                        "kind": "archive",
                        "also_image": true,
                        "path": raw,
                        "suggested_target_dir": suggested.to_string_lossy().to_string()
                    });
                }
            }
            return json!({ "kind": "image", "path": raw });
        }
        if matches!(
            ext.as_str(),
            "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" | "mp3" | "ogg" | "mp4"
        ) {
            return json!({ "kind": "image", "path": raw });
        }
    }
    json!({ "kind": "unknown", "path": raw })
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
    use crate::workspace::init_workspace;
    use std::{
        sync::{
            mpsc::{self, RecvTimeoutError},
            Barrier,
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
                    "request": { "message": "hi", "mode": "editdisplay", "user_name": "Jaeyeon" }
                }),
            )
            .unwrap();
        assert_eq!(
            sim.value
                .get("after_cbs")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "Hello Jaeyeon from unsaved memory"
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
                    .dispatch_with_meta(
                        "load_workspace",
                        json!({ "workspaceDir": dir_load }),
                    )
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
            .snapshots
            .lock()
            .unwrap()
            .get(&canonical_or_raw(&ws))
            .cloned()
            .expect("workspace snapshot should exist");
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

        let pre_init_lock = session.workspace_lock(&ws_a_str);
        session
            .dispatch_with_meta(
                "init_new_workspace",
                json!({ "workspaceDir": ws_a_str, "kind": "charx", "name": "Alpha" }),
            )
            .unwrap();
        let post_init_lock = session.workspace_lock(&ws_a_str);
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
            let res = s_diag.dispatch_with_meta(
                "diagnose_workspace",
                json!({ "workspaceDir": dir_a_diag }),
            );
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
        let out_charx = stage.path().join("packed_a.charx").to_string_lossy().to_string();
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
}
