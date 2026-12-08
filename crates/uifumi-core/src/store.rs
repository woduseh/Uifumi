use crate::{
    codec_charx::normalize_zip_path,
    diagnose::{
        append_workspace_sidecar_diagnostics, diagnose_document_incremental, DiagnosisReport,
        IncrementalDiagnosisCache,
    },
    uimori::UimoriDeepLink,
    watcher::canonical_or_raw,
    workspace::{
        check_workspace_baselines_clean, collect_normalized_managed_disk_files,
        collect_normalized_managed_disk_files_under, load_workspace, materialize_workspace_files,
        read_normalized_disk_file, reload_workspace_paths, save_delta_files_with_cas,
        save_workspace_incremental_with_options, try_render_fast_patch_files, SaveConflict,
        WorkspaceDocument, WorkspacePatch,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

pub struct WorkspaceEntry {
    pub document: WorkspaceDocument,
    pub disk_baselines: BTreeMap<String, Vec<u8>>,
    pub diag_cache: Mutex<IncrementalDiagnosisCache>,
    pub has_pending_unsaved: bool,
}

pub struct StoreSaveResult {
    pub document: WorkspaceDocument,
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    pub conflicts: Vec<SaveConflict>,
}

#[derive(Default)]
pub struct WorkspaceStore {
    slots: Mutex<HashMap<PathBuf, Arc<RwLock<Option<WorkspaceEntry>>>>>,
    opened_roots: Mutex<HashSet<PathBuf>>,
}

impl WorkspaceStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn slot(&self, workspace_dir: &str) -> Arc<RwLock<Option<WorkspaceEntry>>> {
        let key = canonical_or_raw(Path::new(workspace_dir));
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            slots
                .entry(key)
                .or_insert_with(|| Arc::new(RwLock::new(None))),
        )
    }

    pub fn with_read_lock<T>(&self, workspace_dir: &str, f: impl FnOnce() -> T) -> T {
        let lock = self.slot(workspace_dir);
        let _guard = lock.read().unwrap_or_else(|e| e.into_inner());
        f()
    }

    pub fn with_read_locks<T>(&self, dirs: &[&str], f: impl FnOnce() -> T) -> T {
        let mut keyed: Vec<(PathBuf, Arc<RwLock<Option<WorkspaceEntry>>>)> = dirs
            .iter()
            .map(|d| (canonical_or_raw(Path::new(d)), self.slot(d)))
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

    pub fn with_write_lock<T>(&self, workspace_dir: &str, f: impl FnOnce() -> T) -> T {
        let lock = self.slot(workspace_dir);
        let _guard = lock.write().unwrap_or_else(|e| e.into_inner());
        f()
    }

    pub fn mark_opened_root(&self, workspace_dir: &str) {
        let root = canonical_or_raw(Path::new(workspace_dir));
        self.opened_roots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(root);
    }

    pub fn register_workspace(&self, workspace_dir: &str, doc: Option<&WorkspaceDocument>) {
        self.mark_opened_root(workspace_dir);
        if let Some(d) = doc {
            self.store_loaded_doc(workspace_dir, d, None);
        }
    }

    pub fn store_loaded_doc(
        &self,
        workspace_dir: &str,
        doc: &WorkspaceDocument,
        baselines_override: Option<BTreeMap<String, Vec<u8>>>,
    ) {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let baselines = match baselines_override {
            Some(b) => b,
            None => match initial_baselines_for_workspace(Path::new(workspace_dir), doc) {
                Ok(b) => b,
                Err(_) => return,
            },
        };
        if let Some(existing) = guard.as_mut() {
            existing.document = doc.clone();
            existing.disk_baselines = baselines;
            existing.has_pending_unsaved = false;
        } else {
            *guard = Some(WorkspaceEntry {
                document: doc.clone(),
                disk_baselines: baselines,
                diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                has_pending_unsaved: false,
            });
        }
    }

    pub fn close_workspace(&self, workspace_dir: &str) {
        let key = canonical_or_raw(Path::new(workspace_dir));
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.remove(&key);
        let mut roots = self.opened_roots.lock().unwrap_or_else(|e| e.into_inner());
        roots.remove(&key);
        if let Ok(canon) = fs::canonicalize(workspace_dir) {
            roots.remove(&canon);
        }
    }

    pub fn is_dir_within_opened_root(&self, dir_path: &Path) -> bool {
        let Ok(dir_canon) = fs::canonicalize(dir_path) else {
            return false;
        };
        let roots = self.opened_roots.lock().unwrap_or_else(|e| e.into_inner());
        roots
            .iter()
            .any(|root| dir_canon == *root || dir_canon.starts_with(root))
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
        let roots = self.opened_roots.lock().unwrap_or_else(|e| e.into_inner());
        roots
            .iter()
            .any(|root| ws_canon == *root || ws_canon.starts_with(root))
    }

    pub fn resolve_opened_asset_path(&self, full_path: &Path) -> Option<(PathBuf, String)> {
        let full_canon = fs::canonicalize(full_path).ok()?;
        let roots = self.opened_roots.lock().unwrap_or_else(|e| e.into_inner());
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

    pub fn load_into_store(&self, workspace_dir: &str) -> Result<WorkspaceDocument, String> {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);
        let doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
        let baselines = initial_baselines_for_workspace(ws_path, &doc)?;
        self.mark_opened_root(workspace_dir);
        if let Some(existing) = guard.as_mut() {
            existing.document = doc.clone();
            existing.disk_baselines = baselines;
            existing.has_pending_unsaved = false;
        } else {
            *guard = Some(WorkspaceEntry {
                document: doc.clone(),
                disk_baselines: baselines,
                diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                has_pending_unsaved: false,
            });
        }
        Ok(doc)
    }

    pub fn reload_paths(
        &self,
        workspace_dir: &str,
        changed_paths: Vec<String>,
        accept_disk_paths: Vec<String>,
        skip_baseline_paths: Vec<String>,
    ) -> Result<WorkspaceDocument, String> {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);

        let mut combined_paths = changed_paths;
        for ap in &accept_disk_paths {
            if !combined_paths.contains(ap) {
                combined_paths.push(ap.clone());
            }
        }

        if combined_paths.is_empty() || guard.is_none() {
            let doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
            let baselines = initial_baselines_for_workspace(ws_path, &doc)?;
            self.mark_opened_root(workspace_dir);
            if let Some(existing) = guard.as_mut() {
                existing.document = doc.clone();
                if skip_baseline_paths.is_empty() {
                    existing.disk_baselines = baselines;
                    existing.has_pending_unsaved = false;
                } else {
                    let skip_set: HashSet<String> = skip_baseline_paths
                        .iter()
                        .map(|p| normalize_zip_path(p))
                        .collect();
                    let accept_set: HashSet<String> = accept_disk_paths
                        .iter()
                        .map(|p| normalize_zip_path(p))
                        .collect();
                    existing.disk_baselines.retain(|k, _| {
                        baselines.contains_key(k)
                            || (skip_set.contains(k) && !accept_set.contains(k))
                    });
                    for (k, v) in baselines {
                        if !skip_set.contains(&k) || accept_set.contains(&k) {
                            existing.disk_baselines.insert(k, v);
                        }
                    }
                }
            } else {
                *guard = Some(WorkspaceEntry {
                    document: doc.clone(),
                    disk_baselines: baselines,
                    diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                    has_pending_unsaved: false,
                });
            }
            return Ok(doc);
        }

        let entry = guard.as_mut().expect("checked is_some");
        let next_doc = reload_workspace_paths(ws_path, &entry.document, &combined_paths)
            .map_err(|e| e.to_string())?;
        let skip_set: HashSet<String> = skip_baseline_paths
            .iter()
            .map(|p| normalize_zip_path(p))
            .collect();
        let accept_set: HashSet<String> = accept_disk_paths
            .iter()
            .map(|p| normalize_zip_path(p))
            .collect();
        let baseline_paths: Vec<String> = combined_paths
            .iter()
            .filter(|p| {
                let norm = normalize_zip_path(p);
                !skip_set.contains(&norm) || accept_set.contains(&norm)
            })
            .cloned()
            .collect();
        if !baseline_paths.is_empty() {
            update_baselines_for_reloaded_paths(
                ws_path,
                &mut entry.disk_baselines,
                &baseline_paths,
            );
        }
        entry.document = next_doc.clone();
        self.mark_opened_root(workspace_dir);
        Ok(next_doc)
    }

    pub fn apply_patches(
        &self,
        workspace_dir: &str,
        patches: Vec<WorkspacePatch>,
        save: bool,
        force_paths: Vec<String>,
    ) -> Result<StoreSaveResult, String> {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);
        ensure_entry_loaded(ws_path, &mut guard)?;
        let entry = guard.as_mut().expect("loaded");

        let before_doc = entry.document.clone();
        let mut next_doc = before_doc.clone();
        for patch in &patches {
            patch.clone().apply(&mut next_doc);
        }

        if !save {
            if !patches.is_empty() {
                entry.has_pending_unsaved = true;
            }
            entry.document = next_doc.clone();
            return Ok(StoreSaveResult {
                document: next_doc,
                written: Vec::new(),
                deleted: Vec::new(),
                conflicts: Vec::new(),
            });
        }

        let force_set: HashSet<String> = force_paths.into_iter().collect();
        if !entry.has_pending_unsaved {
            if let Some(delta) = try_render_fast_patch_files(&before_doc, &next_doc, &patches)
                .map_err(|e| e.to_string())?
            {
                if force_set.iter().all(|p| delta.contains_key(p)) {
                    let (written, deleted, conflicts) = save_delta_files_with_cas(
                        ws_path,
                        &mut entry.disk_baselines,
                        &delta,
                        &force_set,
                    )
                    .map_err(|e| e.to_string())?;
                    if !conflicts.is_empty() {
                        entry.has_pending_unsaved = true;
                    }
                    entry.document = next_doc.clone();
                    self.mark_opened_root(workspace_dir);
                    return Ok(StoreSaveResult {
                        document: next_doc,
                        written,
                        deleted,
                        conflicts,
                    });
                }
            }
        }

        let report = save_workspace_incremental_with_options(
            ws_path,
            Some(&entry.disk_baselines),
            &next_doc,
            &force_set,
        )
        .map_err(|e| e.to_string())?;

        entry.document = report.document.clone();
        entry.disk_baselines = report.snapshot;
        entry.has_pending_unsaved = !report.conflicts.is_empty();
        self.mark_opened_root(workspace_dir);

        Ok(StoreSaveResult {
            document: report.document,
            written: report.written,
            deleted: report.deleted,
            conflicts: report.conflicts,
        })
    }

    pub fn save_document(
        &self,
        workspace_dir: &str,
        document: Option<WorkspaceDocument>,
        force_paths: Vec<String>,
    ) -> Result<StoreSaveResult, String> {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);

        let (baseline, target_doc) = match (guard.as_ref(), document) {
            (Some(entry), Some(d)) => (Some(entry.disk_baselines.clone()), d),
            (Some(entry), None) => (Some(entry.disk_baselines.clone()), entry.document.clone()),
            (None, Some(d)) => (None, d),
            (None, None) => return Err("열린 워크스페이스 세션이 없습니다.".to_string()),
        };

        let force_set: HashSet<String> = force_paths.into_iter().collect();
        let report = save_workspace_incremental_with_options(
            ws_path,
            baseline.as_ref(),
            &target_doc,
            &force_set,
        )
        .map_err(|e| e.to_string())?;

        self.mark_opened_root(workspace_dir);
        if let Some(existing) = guard.as_mut() {
            existing.document = report.document.clone();
            existing.disk_baselines = report.snapshot;
            existing.has_pending_unsaved = !report.conflicts.is_empty();
        } else {
            *guard = Some(WorkspaceEntry {
                document: report.document.clone(),
                disk_baselines: report.snapshot,
                diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                has_pending_unsaved: !report.conflicts.is_empty(),
            });
        }

        Ok(StoreSaveResult {
            document: report.document,
            written: report.written,
            deleted: report.deleted,
            conflicts: report.conflicts,
        })
    }

    pub fn read_document_with_patches(
        &self,
        workspace_dir: &str,
        patches: &[WorkspacePatch],
    ) -> Result<WorkspaceDocument, String> {
        let lock = self.slot(workspace_dir);
        let guard = lock.read().unwrap_or_else(|e| e.into_inner());
        let mut doc = if let Some(entry) = guard.as_ref() {
            entry.document.clone()
        } else {
            load_workspace(Path::new(workspace_dir)).map_err(|e| e.to_string())?
        };
        for patch in patches {
            patch.clone().apply(&mut doc);
        }
        Ok(doc)
    }

    pub fn diagnose_read_only(
        &self,
        workspace_dir: &str,
        explicit_doc: Option<&WorkspaceDocument>,
        patches: &[WorkspacePatch],
    ) -> Result<DiagnosisReport, String> {
        let ws_path = Path::new(workspace_dir);
        let lock = self.slot(workspace_dir);
        let guard = lock.read().unwrap_or_else(|e| e.into_inner());
        if let Some(doc) = explicit_doc {
            let mut report = if let Some(entry) = guard.as_ref() {
                let mut cache = entry.diag_cache.lock().unwrap_or_else(|e| e.into_inner());
                diagnose_document_incremental(doc, &mut cache)
            } else {
                crate::diagnose::diagnose_document(doc)
            };
            append_workspace_sidecar_diagnostics(ws_path, doc, &mut report);
            return Ok(report);
        }

        if let Some(entry) = guard.as_ref() {
            let mut cache = entry.diag_cache.lock().unwrap_or_else(|e| e.into_inner());
            if patches.is_empty() {
                let mut report = diagnose_document_incremental(&entry.document, &mut cache);
                append_workspace_sidecar_diagnostics(ws_path, &entry.document, &mut report);
                return Ok(report);
            }
            let mut cloned = entry.document.clone();
            for patch in patches {
                patch.clone().apply(&mut cloned);
            }
            let mut report = diagnose_document_incremental(&cloned, &mut cache);
            append_workspace_sidecar_diagnostics(ws_path, &cloned, &mut report);
            return Ok(report);
        }

        let mut doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
        for patch in patches {
            patch.clone().apply(&mut doc);
        }
        let mut report = crate::diagnose::diagnose_document(&doc);
        append_workspace_sidecar_diagnostics(ws_path, &doc, &mut report);
        Ok(report)
    }

    pub fn mutate_doc_with_cas<T, F>(
        &self,
        workspace_dir: &str,
        mutator: F,
    ) -> Result<(T, WorkspaceDocument, Vec<String>), String>
    where
        F: FnOnce(&Path, &mut WorkspaceDocument) -> Result<(T, bool), String>,
    {
        self.mutate_doc_with_cas_inner(workspace_dir, false, mutator)
    }

    pub fn mutate_doc_with_cas_preflight<T, F>(
        &self,
        workspace_dir: &str,
        mutator: F,
    ) -> Result<(T, WorkspaceDocument, Vec<String>), String>
    where
        F: FnOnce(&Path, &mut WorkspaceDocument) -> Result<(T, bool), String>,
    {
        self.mutate_doc_with_cas_inner(workspace_dir, true, mutator)
    }

    fn mutate_doc_with_cas_inner<T, F>(
        &self,
        workspace_dir: &str,
        preflight_clean_baselines: bool,
        mutator: F,
    ) -> Result<(T, WorkspaceDocument, Vec<String>), String>
    where
        F: FnOnce(&Path, &mut WorkspaceDocument) -> Result<(T, bool), String>,
    {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);
        ensure_entry_loaded(ws_path, &mut guard)?;
        let entry = guard.as_mut().expect("loaded");

        if preflight_clean_baselines {
            let diverged = check_workspace_baselines_clean(ws_path, &entry.disk_baselines);
            if !diverged.is_empty() {
                return Err(format!(
                    "외부 편집 충돌이 있어 에셋 작업을 중단했습니다 ({}). 충돌을 먼저 해결한 뒤 다시 실행해 주세요.",
                    diverged.join(", ")
                ));
            }
        }

        let mut candidate = entry.document.clone();
        let (output, should_save) = mutator(ws_path, &mut candidate)?;

        if !should_save {
            entry.document = candidate.clone();
            return Ok((output, candidate, Vec::new()));
        }

        let report = save_workspace_incremental_with_options(
            ws_path,
            Some(&entry.disk_baselines),
            &candidate,
            &HashSet::new(),
        )
        .map_err(|e| e.to_string())?;

        if !report.conflicts.is_empty() {
            let paths: Vec<String> = report.conflicts.iter().map(|c| c.path.clone()).collect();
            return Err(format!(
                "외부 편집 충돌이 있어 작업을 중단했습니다 ({}). 충돌을 먼저 해결한 뒤 다시 실행해 주세요.",
                paths.join(", ")
            ));
        }

        let self_written: Vec<String> = report
            .written
            .iter()
            .chain(report.deleted.iter())
            .cloned()
            .collect();
        entry.document = report.document.clone();
        entry.disk_baselines = report.snapshot;
        entry.has_pending_unsaved = false;
        self.mark_opened_root(workspace_dir);

        Ok((output, report.document, self_written))
    }

    pub fn refresh_assets_only<T, F>(
        &self,
        workspace_dir: &str,
        op: F,
    ) -> Result<(T, WorkspaceDocument), String>
    where
        F: FnOnce(&Path) -> Result<T, String>,
    {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);
        ensure_entry_loaded(ws_path, &mut guard)?;
        let entry = guard.as_mut().expect("loaded");
        let output = op(ws_path)?;
        entry.document.assets =
            crate::workspace::scan_assets(ws_path).map_err(|e| e.to_string())?;
        Ok((output, entry.document.clone()))
    }

    #[cfg(test)]
    pub(crate) fn debug_disk_baselines(
        &self,
        workspace_dir: &str,
    ) -> Option<BTreeMap<String, Vec<u8>>> {
        let lock = self.slot(workspace_dir);
        let guard = lock.read().unwrap_or_else(|e| e.into_inner());
        guard.as_ref().map(|e| e.disk_baselines.clone())
    }
}

fn initial_baselines_for_workspace(
    ws_path: &Path,
    doc: &WorkspaceDocument,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if ws_path.join("uifumi.yaml").is_file() {
        Ok(collect_normalized_managed_disk_files(ws_path))
    } else {
        materialize_workspace_files(doc).map_err(|e| e.to_string())
    }
}

fn ensure_entry_loaded(ws_path: &Path, slot: &mut Option<WorkspaceEntry>) -> Result<(), String> {
    if slot.is_some() {
        return Ok(());
    }
    let doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
    let baselines = initial_baselines_for_workspace(ws_path, &doc)?;
    *slot = Some(WorkspaceEntry {
        document: doc,
        disk_baselines: baselines,
        diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
        has_pending_unsaved: false,
    });
    Ok(())
}

fn update_baselines_for_reloaded_paths(
    ws_path: &Path,
    baselines: &mut BTreeMap<String, Vec<u8>>,
    reloaded_paths: &[String],
) {
    let mut refreshed_dirs: HashSet<&'static str> = HashSet::new();

    for raw in reloaded_paths {
        let rel = normalize_zip_path(raw);
        let rel = rel.trim_start_matches("./");
        if rel.is_empty()
            || rel.starts_with(".uifumi/")
            || rel == ".uifumi"
            || rel.starts_with("assets/")
        {
            continue;
        }

        let dir_refresh = if rel.starts_with("greetings/")
            && (rel.ends_with("/_order.yaml")
                || rel.ends_with("/_index.yaml")
                || !rel.ends_with(".md"))
        {
            Some("greetings")
        } else if rel.starts_with("lorebook/")
            && (rel.ends_with("/_order.yaml")
                || rel.ends_with("/_index.yaml")
                || !rel.ends_with(".md"))
        {
            Some("lorebook")
        } else if rel.starts_with("scripts/lua/")
            && (rel.ends_with("/_order.yaml")
                || rel.ends_with("/_index.yaml")
                || !rel.ends_with(".lua"))
        {
            Some("scripts/lua")
        } else if rel.starts_with("scripts/regex/")
            && (rel.ends_with("/_order.yaml")
                || rel.ends_with("/_index.yaml")
                || !(rel.ends_with(".yaml") || rel.ends_with(".yml")))
        {
            Some("scripts/regex")
        } else if rel.starts_with("prompts/")
            && (rel.ends_with("/_order.yaml")
                || rel.ends_with("/_index.yaml")
                || !rel.ends_with(".md"))
        {
            Some("prompts")
        } else {
            None
        };

        if let Some(dir_prefix) = dir_refresh {
            if refreshed_dirs.insert(dir_prefix) {
                let prefix_slash = format!("{dir_prefix}/");
                baselines.retain(|k, _| !k.starts_with(&prefix_slash));
                let fresh = collect_normalized_managed_disk_files_under(ws_path, dir_prefix);
                baselines.extend(fresh);
            }
            continue;
        }

        match read_normalized_disk_file(ws_path, rel) {
            Some(bytes) => {
                baselines.insert(rel.to_string(), bytes);
            }
            None => {
                baselines.remove(rel);
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioInstanceInfo {
    pub pid: u32,
    pub port: u16,
    pub nonce: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceChangedNotice {
    pub workspace_dir: String,
    #[serde(default)]
    pub changed_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StudioForwardPayload {
    pub nonce: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deep_link: Option<UimoriDeepLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_workspace: Option<WorkspaceChangedNotice>,
}

pub fn studio_instance_info_path() -> Option<PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let trimmed = local.trim();
        if !trimmed.is_empty() {
            return Some(
                PathBuf::from(trimmed)
                    .join("Uifumi")
                    .join("studio-instance.json"),
            );
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|h| {
            PathBuf::from(h)
                .join(".uifumi")
                .join("studio-instance.json")
        })
}

pub fn notify_studio_workspace_changed(workspace_dir: &Path, changed_paths: &[String]) {
    let Some(path) = studio_instance_info_path() else {
        return;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let Ok(info) = serde_json::from_str::<StudioInstanceInfo>(&raw) else {
        return;
    };
    let Ok(sock_addr) = format!("127.0.0.1:{}", info.port).parse() else {
        return;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&sock_addr, Duration::from_millis(80)) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(80)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(80)));
    let normalized_ws = canonical_or_raw(workspace_dir)
        .to_string_lossy()
        .strip_prefix(r"\\?\")
        .map(String::from)
        .unwrap_or_else(|| {
            canonical_or_raw(workspace_dir)
                .to_string_lossy()
                .to_string()
        });
    let payload = StudioForwardPayload {
        nonce: info.nonce,
        deep_link: None,
        changed_workspace: Some(WorkspaceChangedNotice {
            workspace_dir: normalized_ws,
            changed_paths: changed_paths.to_vec(),
        }),
    };
    let Ok(line) = serde_json::to_string(&payload) else {
        return;
    };
    if stream.write_all(format!("{line}\n").as_bytes()).is_err() {
        return;
    }
    let _ = stream.flush();
    let mut reply = String::new();
    let mut reader = BufReader::new(stream);
    let _ = reader.read_line(&mut reply);
}
