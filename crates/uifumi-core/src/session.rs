use crate::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset, import_asset_bytes,
        import_asset_files, list_workspace_assets, optimize_assets_webp, rename_workspace_asset,
        UploadedAssetBytes,
    },
    codec_charx::parse_png_card,
    danbooru::{search_tags, validate_tags},
    diagnose::{diagnose_document, diagnose_workspace},
    diff::diff_targets,
    doctor::{verify_archive_roundtrip, verify_workspace_roundtrip},
    refactor::rename_workspace_variable,
    simulate::{simulate_document, simulate_single_regex, simulate_workspace, SimulateRequest},
    uimori::{
        get_uimori_link, list_uimori_library, pull_from_uimori, push_to_uimori, UimoriPullRequest,
        UimoriPushRequest,
    },
    workspace::{
        init_workspace, load_workspace, materialize_workspace_files, pack_from_dir,
        save_workspace_incremental, unpack_to_dir, ArtifactKind, RegexItem, WorkspaceDocument,
    },
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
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
    snapshots: Mutex<HashMap<String, BTreeMap<String, Vec<u8>>>>,
    opened_roots: Mutex<HashSet<PathBuf>>,
}

impl StudioSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_workspace(&self, workspace_dir: &str, doc: Option<&WorkspaceDocument>) {
        let root = canonical_or_raw(Path::new(workspace_dir));
        if let Ok(mut roots) = self.opened_roots.lock() {
            roots.insert(root);
        }
        if let Some(d) = doc {
            self.store_snapshot(workspace_dir, d);
        }
    }

    pub fn store_snapshot(&self, workspace_dir: &str, doc: &WorkspaceDocument) {
        if let Ok(snap) = materialize_workspace_files(doc) {
            if let Ok(mut guard) = self.snapshots.lock() {
                guard.insert(workspace_dir.to_string(), snap);
            }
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
        let Ok(roots) = self.opened_roots.lock() else {
            return false;
        };
        roots
            .iter()
            .any(|root| ws_canon == *root || ws_canon.starts_with(root))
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
        if let Ok(next_snap) = materialize_workspace_files(&doc) {
            if let Ok(mut guard) = self.snapshots.lock() {
                if let Some(prev) = guard.get(workspace_dir) {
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
                guard.insert(workspace_dir.to_string(), next_snap);
            }
        }
        (Some(doc), changed)
    }

    pub fn dispatch_with_meta(&self, cmd: &str, params: Value) -> Result<DispatchOutcome, String> {
        let get_val = |camel: &str, snake: &str| -> Option<&Value> {
            params.get(camel).or_else(|| params.get(snake))
        };
        let get_str = |camel: &str, snake: &str| -> Result<String, String> {
            get_val(camel, snake)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or_else(|| format!("필수 파라미터 누락: {camel}"))
        };

        match cmd {
            "open_archive_unpack" => {
                let src = get_str("sourcePath", "source_path")?;
                let dst = get_str("targetDir", "target_dir")?;
                let summary =
                    unpack_to_dir(Path::new(&src), Path::new(&dst)).map_err(|e| e.to_string())?;
                let doc = load_workspace(Path::new(&dst)).ok();
                self.register_workspace(&dst, doc.as_ref());
                let roundtrip = verify_archive_roundtrip(Path::new(&src)).ok();
                let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
                if let (Some(obj), Some(rt)) = (val.as_object_mut(), roundtrip) {
                    obj.insert(
                        "roundtrip".into(),
                        serde_json::to_value(rt).unwrap_or(Value::Null),
                    );
                }
                Ok(DispatchOutcome {
                    value: val,
                    opened_workspace: Some(dst),
                    self_written_paths: Vec::new(),
                })
            }
            "init_new_workspace" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let kind_str = get_str("kind", "kind")?;
                let name = get_str("name", "name")?;
                let kind = match kind_str.as_str() {
                    "risum" => ArtifactKind::Risum,
                    "risup" => ArtifactKind::Risup,
                    _ => ArtifactKind::Charx,
                };
                let doc =
                    init_workspace(Path::new(&dir), kind, &name).map_err(|e| e.to_string())?;
                self.register_workspace(&dir, Some(&doc));
                Ok(DispatchOutcome {
                    value: serde_json::to_value(doc).map_err(|e| e.to_string())?,
                    opened_workspace: Some(dir),
                    self_written_paths: Vec::new(),
                })
            }
            "load_workspace" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let doc = load_workspace(Path::new(&dir)).map_err(|e| e.to_string())?;
                self.register_workspace(&dir, Some(&doc));
                Ok(DispatchOutcome {
                    value: serde_json::to_value(doc).map_err(|e| e.to_string())?,
                    opened_workspace: Some(dir),
                    self_written_paths: Vec::new(),
                })
            }
            "save_workspace" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let doc_val = params
                    .get("document")
                    .cloned()
                    .ok_or_else(|| "document 파라미터가 필요합니다.".to_string())?;
                let doc: WorkspaceDocument =
                    serde_json::from_value(doc_val).map_err(|e| e.to_string())?;
                let baseline = self
                    .snapshots
                    .lock()
                    .ok()
                    .and_then(|g| g.get(&dir).cloned());
                let report = save_workspace_incremental(Path::new(&dir), baseline.as_ref(), &doc)
                    .map_err(|e| e.to_string())?;
                let self_written: Vec<String> = report
                    .written
                    .iter()
                    .chain(report.deleted.iter())
                    .cloned()
                    .collect();
                if let Ok(mut guard) = self.snapshots.lock() {
                    guard.insert(dir.clone(), report.snapshot);
                }
                if let Ok(mut roots) = self.opened_roots.lock() {
                    roots.insert(canonical_or_raw(Path::new(&dir)));
                }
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
            }
            "pack_workspace" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let out = get_str("outputPath", "output_path")?;
                let report = pack_from_dir(Path::new(&dir), Path::new(&out))
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "push_to_uimori" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let req_val = params.get("request").cloned().unwrap_or_else(|| json!({}));
                let req: UimoriPushRequest =
                    serde_json::from_value(req_val).map_err(|e| e.to_string())?;
                let result = push_to_uimori(Path::new(&dir), &req).map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(result).map_err(|e| e.to_string())?,
                ))
            }
            "list_uimori_library" => {
                let base_url = get_str("baseUrl", "base_url")?;
                let token = get_val("accessToken", "access_token")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty());
                let items = list_uimori_library(&base_url, token).map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(items).map_err(|e| e.to_string())?,
                ))
            }
            "pull_from_uimori" => {
                let target_dir = get_str("targetDir", "target_dir")?;
                let req_val = params.get("request").cloned().unwrap_or_else(|| json!({}));
                let req: UimoriPullRequest =
                    serde_json::from_value(req_val).map_err(|e| e.to_string())?;
                let out =
                    pull_from_uimori(&req, Path::new(&target_dir)).map_err(|e| e.to_string())?;
                let doc = load_workspace(Path::new(&target_dir)).ok();
                self.register_workspace(&target_dir, doc.as_ref());
                Ok(DispatchOutcome {
                    value: serde_json::to_value(out).map_err(|e| e.to_string())?,
                    opened_workspace: Some(target_dir),
                    self_written_paths: Vec::new(),
                })
            }
            "get_uimori_link" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let link = get_uimori_link(Path::new(&dir));
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(link).map_err(|e| e.to_string())?,
                ))
            }
            "doctor_target" => {
                let target = get_str("targetPath", "target_path")?;
                let p = Path::new(&target);
                let report = if p.is_dir() {
                    verify_workspace_roundtrip(p)
                } else {
                    verify_archive_roundtrip(p)
                }
                .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "rename_variable" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let old_name = get_str("oldName", "old_name")?;
                let new_name = get_str("newName", "new_name")?;
                let report = rename_workspace_variable(Path::new(&dir), &old_name, &new_name)
                    .map_err(|e| e.to_string())?;
                let extra = report.updated_files.clone();
                let (doc, written) = self.refresh_after_disk_mutation(&dir, extra);
                let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                if let (Some(obj), Some(d)) = (val.as_object_mut(), doc) {
                    obj.insert(
                        "document".into(),
                        serde_json::to_value(d).unwrap_or(Value::Null),
                    );
                }
                Ok(DispatchOutcome {
                    value: val,
                    opened_workspace: None,
                    self_written_paths: written,
                })
            }
            "simulate_single_regex" => {
                let rule_val = params.get("rule").cloned().unwrap_or_else(|| json!({}));
                let rule: RegexItem =
                    serde_json::from_value(rule_val).map_err(|e| e.to_string())?;
                let sample = get_val("sampleText", "sample_text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let user_name = get_val("userName", "user_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("User");
                let doc = if let Some(doc_val) = params.get("document").filter(|v| !v.is_null()) {
                    serde_json::from_value::<WorkspaceDocument>(doc_val.clone())
                        .map_err(|e| e.to_string())?
                } else {
                    let dir = get_str("workspaceDir", "workspace_dir")?;
                    load_workspace(Path::new(&dir)).map_err(|e| e.to_string())?
                };
                let out = simulate_single_regex(
                    &doc,
                    &rule,
                    sample,
                    user_name,
                    &BTreeMap::new(),
                    &BTreeMap::new(),
                )?;
                Ok(DispatchOutcome::ok(json!({ "output": out })))
            }
            "diff_targets" => {
                let left = get_str("leftPath", "left_path")?;
                let right = get_str("rightPath", "right_path")?;
                let report = diff_targets(Path::new(&left), Path::new(&right))
                    .map_err(|e| e.to_string())?;
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "diagnose_workspace" => {
                let report = if let Some(doc_val) = params.get("document").filter(|v| !v.is_null())
                {
                    let doc: WorkspaceDocument =
                        serde_json::from_value(doc_val.clone()).map_err(|e| e.to_string())?;
                    diagnose_document(&doc)
                } else {
                    let dir = get_str("workspaceDir", "workspace_dir")?;
                    diagnose_workspace(Path::new(&dir)).map_err(|e| e.to_string())?
                };
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(report).map_err(|e| e.to_string())?,
                ))
            }
            "simulate_workspace" => {
                let req_val = params.get("request").cloned().unwrap_or_else(|| json!({}));
                let req: SimulateRequest =
                    serde_json::from_value(req_val).map_err(|e| e.to_string())?;
                let out = if let Some(doc_val) = params.get("document").filter(|v| !v.is_null()) {
                    let doc: WorkspaceDocument =
                        serde_json::from_value(doc_val.clone()).map_err(|e| e.to_string())?;
                    simulate_document(&doc, &req)
                } else {
                    let dir = get_str("workspaceDir", "workspace_dir")?;
                    simulate_workspace(Path::new(&dir), &req).map_err(|e| e.to_string())?
                };
                Ok(DispatchOutcome::ok(
                    serde_json::to_value(out).map_err(|e| e.to_string())?,
                ))
            }
            "manage_assets" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let action = get_str("action", "action")?;
                let ws = Path::new(&dir);
                match action.as_str() {
                    "list" => Ok(DispatchOutcome::ok(
                        serde_json::to_value(list_workspace_assets(ws).map_err(|e| e.to_string())?)
                            .map_err(|e| e.to_string())?,
                    )),
                    "analyze_wizard" => Ok(DispatchOutcome::ok(
                        serde_json::to_value(analyze_asset_wizard(ws).map_err(|e| e.to_string())?)
                            .map_err(|e| e.to_string())?,
                    )),
                    "optimize_webp" => {
                        let report = optimize_assets_webp(ws).map_err(|e| e.to_string())?;
                        let mut extra = report.updated_files.clone();
                        for detail in &report.details {
                            if let Some((old_p, rest)) = detail.split_once(" -> ") {
                                extra.push(old_p.trim().to_string());
                                if let Some((new_p, _)) = rest.split_once(" (") {
                                    extra.push(new_p.trim().to_string());
                                }
                            }
                        }
                        let (doc, written) = self.refresh_after_disk_mutation(&dir, extra);
                        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        attach_document(&mut val, doc);
                        Ok(DispatchOutcome {
                            value: val,
                            opened_workspace: None,
                            self_written_paths: written,
                        })
                    }
                    "apply_wizard" => {
                        let target = get_val("target", "target")
                            .and_then(|v| v.as_str())
                            .unwrap_or("global_note");
                        let custom =
                            get_val("customBlock", "custom_block").and_then(|v| v.as_str());
                        let block =
                            apply_asset_wizard(ws, target, custom).map_err(|e| e.to_string())?;
                        let (doc, written) = self.refresh_after_disk_mutation(&dir, Vec::new());
                        let mut val = json!({ "block": block });
                        attach_document(&mut val, doc);
                        Ok(DispatchOutcome {
                            value: val,
                            opened_workspace: None,
                            self_written_paths: written,
                        })
                    }
                    "import_files" => {
                        let paths: Vec<String> = get_val("sourcePaths", "source_paths")
                            .and_then(|v| v.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let convert_webp = get_val("convertWebp", "convert_webp")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let subdir = get_val("subdir", "subdir")
                            .and_then(|v| v.as_str())
                            .unwrap_or("other");
                        let report = import_asset_files(ws, &paths, subdir, convert_webp)
                            .map_err(|e| e.to_string())?;
                        let extra = report.imported.clone();
                        let (doc, written) = self.refresh_after_disk_mutation(&dir, extra);
                        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        attach_document(&mut val, doc);
                        Ok(DispatchOutcome {
                            value: val,
                            opened_workspace: None,
                            self_written_paths: written,
                        })
                    }
                    "import_bytes" => {
                        let items: Vec<UploadedAssetBytes> = serde_json::from_value(
                            params.get("items").cloned().unwrap_or_else(|| json!([])),
                        )
                        .map_err(|e| e.to_string())?;
                        let convert_webp = get_val("convertWebp", "convert_webp")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let subdir = get_val("subdir", "subdir")
                            .and_then(|v| v.as_str())
                            .unwrap_or("other");
                        let report = import_asset_bytes(ws, &items, subdir, convert_webp)
                            .map_err(|e| e.to_string())?;
                        let extra = report.imported.clone();
                        let (doc, written) = self.refresh_after_disk_mutation(&dir, extra);
                        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        attach_document(&mut val, doc);
                        Ok(DispatchOutcome {
                            value: val,
                            opened_workspace: None,
                            self_written_paths: written,
                        })
                    }
                    "rename" => {
                        let rel = get_str("relPath", "rel_path")?;
                        let new_name = get_str("newName", "new_name")?;
                        let report = rename_workspace_asset(ws, &rel, &new_name)
                            .map_err(|e| e.to_string())?;
                        let mut extra = vec![rel, report.path.clone()];
                        extra.extend(report.updated_files.iter().cloned());
                        let (doc, written) = self.refresh_after_disk_mutation(&dir, extra);
                        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
                        attach_document(&mut val, doc);
                        Ok(DispatchOutcome {
                            value: val,
                            opened_workspace: None,
                            self_written_paths: written,
                        })
                    }
                    "delete" => {
                        let rel = get_str("relPath", "rel_path")?;
                        delete_workspace_asset(ws, &rel).map_err(|e| e.to_string())?;
                        let (doc, written) = self.refresh_after_disk_mutation(&dir, vec![rel]);
                        let mut val = json!({ "ok": true });
                        attach_document(&mut val, doc);
                        Ok(DispatchOutcome {
                            value: val,
                            opened_workspace: None,
                            self_written_paths: written,
                        })
                    }
                    other => Err(format!("지원하지 않는 에셋 작업입니다: {other}")),
                }
            }
            "search_danbooru" => {
                let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let category = params.get("category").and_then(|v| v.as_str());
                let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize;
                let validate_arr = get_val("validateTags", "validate_tags_list")
                    .or_else(|| params.get("validate_tags"))
                    .and_then(|v| v.as_array());
                let val = if let Some(tags_arr) = validate_arr {
                    let tags: Vec<String> = tags_arr
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                    serde_json::to_value(validate_tags(&tags)).map_err(|e| e.to_string())?
                } else {
                    serde_json::to_value(search_tags(query, category, limit))
                        .map_err(|e| e.to_string())?
                };
                Ok(DispatchOutcome::ok(val))
            }
            "inspect_dropped_path" => {
                let raw = get_str("path", "path")?;
                Ok(DispatchOutcome::ok(inspect_dropped_path(&raw)))
            }
            "open_in_os" => {
                let dir = get_str("workspaceDir", "workspace_dir")?;
                let target = get_str("target", "target")?;
                open_in_os(&dir, &target);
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
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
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
                if parse_png_card(&bytes).is_ok() {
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

fn open_in_os(dir: &str, target: &str) {
    match target {
        "explorer" => {
            let _ = Command::new("explorer.exe").arg(dir).spawn();
        }
        "terminal" => {
            let _ = Command::new("wt.exe")
                .args(["-d", dir])
                .spawn()
                .or_else(|_| {
                    Command::new("powershell.exe")
                        .args(["-NoExit", "-Command", &format!("Set-Location '{dir}'")])
                        .spawn()
                });
        }
        "antigravity" => {
            let _ = Command::new("agy").arg(dir).spawn();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::init_workspace;

    #[test]
    fn studio_session_enforces_opened_root_and_supports_in_memory_simulation() {
        let base = std::env::temp_dir().join(format!(
            "uifumi_session_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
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
        let _ = fs::remove_dir_all(&base);
    }
}
