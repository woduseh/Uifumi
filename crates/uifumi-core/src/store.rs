use crate::{
    codec_charx::normalize_zip_path,
    diagnose::{
        append_workspace_sidecar_diagnostics, diagnose_document_incremental, DiagnosisReport,
        IncrementalDiagnosisCache,
    },
    uimori::UimoriDeepLink,
    watcher::canonical_or_raw,
    workspace::{
        check_save_conflicts, check_workspace_baselines_clean,
        collect_normalized_managed_disk_files, collect_normalized_managed_disk_files_under,
        load_workspace, materialize_workspace_files, read_normalized_disk_file,
        reload_workspace_paths, save_delta_files_with_cas, save_workspace_incremental_with_options,
        workspace_changes, FileDelta, SaveConflict, SavePolicy, WorkspaceDocument, WorkspacePatch,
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
    pending: FileDelta,
}

pub struct StoreSaveResult {
    pub document: WorkspaceDocument,
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    pub conflicts: Vec<SaveConflict>,
}

pub(crate) struct WorkspaceEdit {
    pub document: WorkspaceDocument,
    original: WorkspaceDocument,
    disk_baselines: BTreeMap<String, Vec<u8>>,
}

impl WorkspaceEdit {
    pub fn load(path: &Path) -> crate::Result<Self> {
        let disk_baselines = collect_normalized_managed_disk_files(path);
        let original = load_workspace(path)?;
        Ok(Self {
            document: original.clone(),
            original,
            disk_baselines,
        })
    }

    pub fn save(mut self, path: &Path) -> crate::Result<()> {
        let delta = workspace_changes(&self.original, &mut self.document)?;
        let (_, _, conflicts) = save_delta_files_with_cas(
            path,
            &mut self.disk_baselines,
            &delta,
            &SavePolicy::default(),
            &self.document,
        )?;
        check_save_conflicts(&conflicts)
    }
}

enum SaveMode {
    Buffer,
    ResolveConflicts,
    AbortOnConflict,
}

impl WorkspaceEntry {
    fn persist(
        &mut self,
        path: &Path,
        mut next: WorkspaceDocument,
        policy: &SavePolicy,
        mode: SaveMode,
    ) -> Result<StoreSaveResult, String> {
        let mut pending = self.pending.clone();
        pending.extend(workspace_changes(&self.document, &mut next).map_err(|e| e.to_string())?);
        let (written, deleted, conflicts) = if matches!(mode, SaveMode::Buffer) {
            Default::default()
        } else {
            let (written, deleted, conflicts) =
                save_delta_files_with_cas(path, &mut self.disk_baselines, &pending, policy, &next)
                    .map_err(|e| e.to_string())?;
            if matches!(mode, SaveMode::AbortOnConflict) {
                check_save_conflicts(&conflicts).map_err(|e| e.to_string())?;
            }
            pending.retain(|p, _| !policy.resolved(p, &conflicts));
            (written, deleted, conflicts)
        };

        self.pending = pending;
        self.document = next.clone();
        Ok(StoreSaveResult {
            document: next,
            written,
            deleted,
            conflicts,
        })
    }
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
            existing.pending.clear();
        } else {
            *guard = Some(WorkspaceEntry {
                document: doc.clone(),
                disk_baselines: baselines,
                diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                pending: FileDelta::new(),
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
        let baselines = collect_normalized_managed_disk_files(ws_path);
        let doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
        self.mark_opened_root(workspace_dir);
        if let Some(existing) = guard.as_mut() {
            existing.document = doc.clone();
            existing.disk_baselines = baselines;
            existing.pending.clear();
        } else {
            *guard = Some(WorkspaceEntry {
                document: doc.clone(),
                disk_baselines: baselines,
                diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                pending: FileDelta::new(),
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

        let mut protected: HashSet<String> = skip_baseline_paths
            .iter()
            .map(|p| normalize_zip_path(p))
            .collect();
        let mut combined_paths = changed_paths;
        for ap in accept_disk_paths {
            protected.remove(&normalize_zip_path(&ap));
            if !combined_paths.contains(&ap) {
                combined_paths.push(ap);
            }
        }

        if combined_paths.is_empty() || guard.is_none() {
            let mut baselines = collect_normalized_managed_disk_files(ws_path);
            let doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
            self.mark_opened_root(workspace_dir);
            if let Some(existing) = guard.as_mut() {
                existing.document = doc.clone();
                existing.pending.retain(|k, _| protected.contains(k));
                for path in protected {
                    match existing.disk_baselines.remove(&path) {
                        Some(old) => {
                            baselines.insert(path, old);
                        }
                        None => {
                            baselines.remove(&path);
                        }
                    }
                }
                existing.disk_baselines = baselines;
            } else {
                *guard = Some(WorkspaceEntry {
                    document: doc.clone(),
                    disk_baselines: baselines,
                    diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                    pending: FileDelta::new(),
                });
            }
            return Ok(doc);
        }

        let entry = guard.as_mut().expect("checked is_some");
        let next_doc = reload_workspace_paths(ws_path, &entry.document, &combined_paths)
            .map_err(|e| e.to_string())?;
        update_baselines_for_reloaded_paths(ws_path, entry, &combined_paths, &protected);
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
        self.apply_patches_with_policy(
            workspace_dir,
            patches,
            save,
            SavePolicy::force_only(force_paths.into_iter().collect()),
        )
    }

    pub(crate) fn apply_patches_with_policy(
        &self,
        workspace_dir: &str,
        patches: Vec<WorkspacePatch>,
        save: bool,
        policy: SavePolicy,
    ) -> Result<StoreSaveResult, String> {
        let lock = self.slot(workspace_dir);
        let mut guard = lock.write().unwrap_or_else(|e| e.into_inner());
        let ws_path = Path::new(workspace_dir);
        ensure_entry_loaded(ws_path, &mut guard)?;
        let entry = guard.as_mut().expect("loaded");

        let mut next_doc = entry.document.clone();
        for patch in patches {
            patch.apply(&mut next_doc);
        }
        let saved = entry.persist(
            ws_path,
            next_doc,
            &policy,
            if save {
                SaveMode::ResolveConflicts
            } else {
                SaveMode::Buffer
            },
        )?;
        self.mark_opened_root(workspace_dir);
        Ok(saved)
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
        let force_set = force_paths.into_iter().collect();
        let saved = if let Some(entry) = guard.as_mut() {
            let next = document.unwrap_or_else(|| entry.document.clone());
            entry.persist(
                ws_path,
                next,
                &SavePolicy::force_only(force_set),
                SaveMode::ResolveConflicts,
            )?
        } else {
            let target =
                document.ok_or_else(|| "열린 워크스페이스 세션이 없습니다.".to_string())?;
            let report =
                save_workspace_incremental_with_options(ws_path, None, &target, &force_set)
                    .map_err(|e| e.to_string())?;
            check_save_conflicts(&report.conflicts).map_err(|e| e.to_string())?;
            *guard = Some(WorkspaceEntry {
                document: report.document.clone(),
                disk_baselines: report.snapshot,
                diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
                pending: FileDelta::new(),
            });
            StoreSaveResult {
                document: report.document,
                written: report.written,
                deleted: report.deleted,
                conflicts: report.conflicts,
            }
        };
        self.mark_opened_root(workspace_dir);
        Ok(saved)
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

        let report = entry.persist(
            ws_path,
            candidate,
            &SavePolicy::default(),
            SaveMode::AbortOnConflict,
        )?;
        let self_written = report.written.into_iter().chain(report.deleted).collect();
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
    let baselines = collect_normalized_managed_disk_files(ws_path);
    let doc = load_workspace(ws_path).map_err(|e| e.to_string())?;
    *slot = Some(WorkspaceEntry {
        document: doc,
        disk_baselines: baselines,
        diag_cache: Mutex::new(IncrementalDiagnosisCache::default()),
        pending: FileDelta::new(),
    });
    Ok(())
}

fn update_baselines_for_reloaded_paths(
    ws_path: &Path,
    entry: &mut WorkspaceEntry,
    reloaded_paths: &[String],
    protected: &HashSet<String>,
) {
    let baselines = &mut entry.disk_baselines;
    let mut refreshed_dirs: HashSet<&'static str> = HashSet::new();

    for raw in reloaded_paths {
        let rel = normalize_zip_path(raw);
        let rel = rel.trim_start_matches("./");
        if rel.is_empty()
            || protected.contains(rel)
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
                let keep = |k: &str| !k.starts_with(&prefix_slash) || protected.contains(k);
                baselines.retain(|k, _| keep(k));
                entry.pending.retain(|k, _| keep(k));
                let fresh = collect_normalized_managed_disk_files_under(ws_path, dir_prefix);
                baselines.extend(fresh.into_iter().filter(|(k, _)| !protected.contains(k)));
            }
            continue;
        }

        entry.pending.remove(rel);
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
