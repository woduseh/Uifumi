use crate::{
    codec_charx::normalize_zip_path,
    frontmatter::{normalize_lf, render_frontmatter, serialize_yaml_safe},
    workspace::{
        model::{
            ArtifactKind, GreetingItem, GreetingOrderFile, GreetingOrderRecord,
            IncrementalSaveReport, LoreFolderRecord, LoreOrderFile, LorebookItem, LuaOrderFile,
            LuaOrderRecord, LuaTriggerItem, PromptBlockItem, RawSidecar, RegexItem, SaveConflict,
            SimpleOrderFile, WorkspaceDocument, WORKSPACE_FORMAT_VERSION,
        },
        slug::{assign_stable_dirname, assign_stable_filename, sanitize_slug, write_atomic},
        triggers::LUA_TRIGGER_SLOT_KEY,
    },
    Result,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use uuid::Uuid;

fn put_text_if_nonempty(
    files: &mut BTreeMap<String, Vec<u8>>,
    rel: &str,
    content: &str,
    keep_if_empty: bool,
) {
    let lf = normalize_lf(content);
    if !keep_if_empty && lf.is_empty() {
        return;
    }
    files.insert(rel.to_string(), lf.into_bytes());
}

pub(crate) fn read_raw_bytes(workspace_dir: &Path) -> Result<Option<Vec<u8>>> {
    read_disk_file(&workspace_dir.join(".uifumi").join("raw.json"))
}

fn overlay_legacy_uimori_files(workspace_dir: &Path, raw: &mut RawSidecar) {
    let profiles: Option<Value> = fs::read_to_string(workspace_dir.join("illustration-profiles.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok())
        .filter(Value::is_array);
    let guide: Option<Value> = fs::read_to_string(workspace_dir.join("translation-guide.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(s.trim_start_matches('\u{feff}')).ok())
        .filter(Value::is_object);
    if profiles.is_none() && guide.is_none() {
        return;
    }

    let kind = raw.kind.unwrap_or(ArtifactKind::Charx);
    let container_opt = match kind {
        ArtifactKind::Charx => {
            let card = raw
                .card
                .get_or_insert_with(|| serde_json::json!({ "spec": "chara_card_v3", "spec_version": "3.0", "data": {} }));
            card.as_object_mut().and_then(|root| {
                root.entry("data")
                    .or_insert_with(|| serde_json::json!({}))
                    .as_object_mut()
            })
        }
        ArtifactKind::Risum => {
            let mod_val = raw
                .module_json
                .get_or_insert_with(|| serde_json::json!({ "type": "risuModule", "module": {} }));
            if mod_val.get("module").is_some() {
                mod_val.get_mut("module").and_then(Value::as_object_mut)
            } else {
                mod_val.as_object_mut()
            }
        }
        ArtifactKind::Risup => None,
    };

    if let Some(container) = container_opt {
        let exts = container
            .entry("extensions".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !exts.is_object() {
            *exts = serde_json::json!({});
        }
        let uimori = exts
            .as_object_mut()
            .unwrap()
            .entry("uimori".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !uimori.is_object() {
            *uimori = serde_json::json!({});
        }
        let uobj = uimori.as_object_mut().unwrap();
        if let Some(p) = profiles {
            uobj.insert("illustrationProfiles".into(), p);
        }
        if let Some(g) = guide {
            uobj.insert("translationGuide".into(), g);
        }
    }
}

pub(crate) fn load_raw_sidecar(workspace_dir: &Path) -> Result<RawSidecar> {
    let mut sidecar = match read_raw_bytes(workspace_dir)? {
        Some(raw) => serde_json::from_slice(&raw)?,
        None => RawSidecar::default(),
    };
    overlay_legacy_uimori_files(workspace_dir, &mut sidecar);
    Ok(sidecar)
}

pub fn read_raw_sidecar(workspace_dir: &Path) -> RawSidecar {
    load_raw_sidecar(workspace_dir).unwrap_or_default()
}

pub fn write_raw_sidecar(workspace_dir: &Path, raw: &RawSidecar) -> Result<()> {
    let p = workspace_dir.join(".uifumi").join("raw.json");
    let bytes = serde_json::to_vec_pretty(raw)?;
    write_atomic(&p, &bytes)
}

fn materialize_selected(
    normalized: &mut WorkspaceDocument,
    peer: Option<&WorkspaceDocument>,
) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    let kind = normalized.kind;
    let peer = peer.filter(|p| p.kind == kind);
    let migrate_legacy_numbered = peer.is_none()
        && normalized
            .manifest
            .format_version
            .is_some_and(|v| v < WORKSPACE_FORMAT_VERSION);

    if peer.is_none_or(|p| p.manifest != normalized.manifest) {
        normalized.manifest.kind = Some(kind);
        normalized.manifest.format_version = Some(WORKSPACE_FORMAT_VERSION);
        let manifest_yaml = serialize_yaml_safe(&normalized.manifest)?;
        files.insert("uifumi.yaml".into(), manifest_yaml.into_bytes());
    }

    let is_preset = kind == ArtifactKind::Risup;
    let is_char = kind == ArtifactKind::Charx;
    let mut text = |rel, field: fn(&WorkspaceDocument) -> &str, keep| {
        if peer.is_none_or(|p| field(p) != field(normalized)) {
            put_text_if_nonempty(&mut files, rel, field(normalized), keep);
        }
    };

    if is_preset {
        text("main-prompt.md", |d| &d.description, false);
        text("jailbreak.md", |d| &d.first_message, false);
    } else {
        text("description.md", |d| &d.description, true);
        text("styles/background.html", |d| &d.background_html, false);
    }
    if is_char {
        text("first-message.md", |d| &d.first_message, true);
        text("scenario.md", |d| &d.scenario, false);
        text("personality.md", |d| &d.personality, false);
        text("creator-notes.md", |d| &d.creator_notes, false);
        text("example-message.md", |d| &d.example_message, false);
    }
    if is_char || is_preset {
        text("global-note.md", |d| &d.global_note, false);
    }
    text("variables.txt", |d| &d.variables, is_preset);
    text("toggles.txt", |d| &d.toggles, is_preset);

    if is_char {
        materialize_onboarding(&mut files, peer, normalized)?;
    }
    if is_char && peer.is_none_or(|p| p.greetings != normalized.greetings) {
        materialize_greetings(
            &mut files,
            &mut normalized.greetings,
            migrate_legacy_numbered,
        )?;
    }
    if !is_preset {
        if peer.is_none_or(|p| p.lorebook != normalized.lorebook) {
            let same_folders = peer.map(|p| p.lorebook.as_slice()).filter(|items| {
                items
                    .iter()
                    .filter(|l| l.mode == "folder")
                    .eq(normalized.lorebook.iter().filter(|l| l.mode == "folder"))
            });
            materialize_lorebook(
                &mut files,
                &mut normalized.lorebook,
                migrate_legacy_numbered,
                same_folders.unwrap_or_default(),
            )?;
        }
        if peer.is_none_or(|p| p.lua_triggers != normalized.lua_triggers) {
            materialize_lua(
                &mut files,
                &mut normalized.lua_triggers,
                migrate_legacy_numbered,
            )?;
        }
        if peer.is_none_or(|p| p.trigger_scripts != normalized.trigger_scripts) {
            materialize_triggers(&mut files, &normalized.trigger_scripts)?;
        }
    } else if peer.is_none_or(|p| p.prompts != normalized.prompts) {
        materialize_prompts(
            &mut files,
            &mut normalized.prompts,
            migrate_legacy_numbered,
            peer.map(|p| p.prompts.as_slice()).unwrap_or_default(),
        )?;
    }
    if peer.is_none_or(|p| p.regex_scripts != normalized.regex_scripts) {
        materialize_regex(
            &mut files,
            &mut normalized.regex_scripts,
            migrate_legacy_numbered,
            peer.map(|p| p.regex_scripts.as_slice()).unwrap_or_default(),
        )?;
    }

    Ok(files)
}

pub fn materialize_workspace_with_doc(
    doc: &WorkspaceDocument,
) -> Result<(BTreeMap<String, Vec<u8>>, WorkspaceDocument)> {
    let mut normalized = doc.clone();
    let files = materialize_selected(&mut normalized, None)?;
    Ok((files, normalized))
}

pub fn materialize_workspace_files(doc: &WorkspaceDocument) -> Result<BTreeMap<String, Vec<u8>>> {
    let (files, _) = materialize_workspace_with_doc(doc)?;
    Ok(files)
}

fn is_managed_dir_file(rel_dir: &str, path: &Path) -> bool {
    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if fname == "_order.yaml" || fname == "_index.yaml" {
        return true;
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase());
    match rel_dir {
        "greetings" | "lorebook" | "prompts" => matches!(ext.as_deref(), Some("md")),
        "scripts/lua" => matches!(ext.as_deref(), Some("lua")),
        "scripts/regex" => matches!(ext.as_deref(), Some("yaml" | "yml")),
        _ => false,
    }
}

fn collect_managed_disk_files(workspace_dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let root_files = [
        "uifumi.yaml",
        "description.md",
        "first-message.md",
        "scenario.md",
        "personality.md",
        "main-prompt.md",
        "jailbreak.md",
        "global-note.md",
        "creator-notes.md",
        "example-message.md",
        "variables.txt",
        "toggles.txt",
        "styles/background.html",
        "onboarding/config.yaml",
        "onboarding/index.html",
        "onboarding/floating-button.html",
        "scripts/triggers.json",
    ];
    for rel in root_files {
        let p = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if p.is_file() {
            if let Ok(bytes) = fs::read(&p) {
                out.insert(rel.to_string(), bytes);
            }
        }
    }
    let managed_dirs = [
        "greetings",
        "lorebook",
        "scripts/lua",
        "scripts/regex",
        "prompts",
    ];
    for rel_dir in managed_dirs {
        let dir = workspace_dir.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
        if dir.is_dir() {
            collect_managed_recursive(workspace_dir, rel_dir, &dir, 0, &mut out);
        }
    }
    out
}

const MAX_MANAGED_WALK_DEPTH: usize = 32;

fn collect_managed_recursive(
    root: &Path,
    rel_dir: &str,
    dir: &Path,
    depth: usize,
    out: &mut BTreeMap<String, Vec<u8>>,
) {
    if depth > MAX_MANAGED_WALK_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if ft.is_dir() && rel_dir == "lorebook" {
            collect_managed_recursive(root, rel_dir, &path, depth + 1, out);
        } else if ft.is_file() && is_managed_dir_file(rel_dir, &path) {
            if let Ok(rel) = path.strip_prefix(root) {
                let norm = normalize_zip_path(&rel.to_string_lossy());
                if !norm.ends_with(".tmp") {
                    if let Ok(bytes) = fs::read(&path) {
                        out.insert(norm, bytes);
                    }
                }
            }
        }
    }
}

pub(crate) fn normalize_disk_bytes_for_cas(bytes: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(bytes) {
        Ok(s) => normalize_lf(s.strip_prefix('\u{feff}').unwrap_or(s)).into_bytes(),
        Err(_) => bytes.to_vec(),
    }
}

pub(crate) fn collect_normalized_managed_disk_files(
    workspace_dir: &Path,
) -> BTreeMap<String, Vec<u8>> {
    collect_managed_disk_files(workspace_dir)
        .into_iter()
        .map(|(k, v)| (k, normalize_disk_bytes_for_cas(&v)))
        .collect()
}

pub(crate) fn read_normalized_disk_file(workspace_dir: &Path, rel: &str) -> Option<Vec<u8>> {
    try_read_normalized_disk_file(workspace_dir, rel)
        .ok()
        .flatten()
}

pub(crate) fn try_read_normalized_disk_file(
    workspace_dir: &Path,
    rel: &str,
) -> Result<Option<Vec<u8>>> {
    let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    Ok(read_disk_file(&target)?
        .as_deref()
        .map(normalize_disk_bytes_for_cas))
}

pub(crate) fn collect_normalized_managed_disk_files_under(
    workspace_dir: &Path,
    rel_dir: &str,
) -> BTreeMap<String, Vec<u8>> {
    let mut raw = BTreeMap::new();
    let dir = workspace_dir.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
    if dir.is_dir() {
        collect_managed_recursive(workspace_dir, rel_dir, &dir, 0, &mut raw);
    }
    raw.into_iter()
        .map(|(k, v)| (k, normalize_disk_bytes_for_cas(&v)))
        .collect()
}

type FileMap = BTreeMap<String, Vec<u8>>;
pub(crate) type FileDelta = BTreeMap<String, Option<Vec<u8>>>;

fn file_delta(previous: &FileMap, mut next: FileMap) -> FileDelta {
    let mut delta = FileDelta::new();
    for (path, bytes) in previous {
        let value = next.remove(path);
        if value.as_ref() != Some(bytes) {
            delta.insert(path.clone(), value);
        }
    }
    delta.extend(next.into_iter().map(|(path, bytes)| (path, Some(bytes))));
    delta
}

// Compare like-for-like renderings for intent, but compare actual disk bytes for CAS.
pub(crate) fn workspace_changes(
    before: &WorkspaceDocument,
    after: &mut WorkspaceDocument,
) -> Result<FileDelta> {
    let previous = materialize_selected(&mut before.clone(), Some(after))?;
    let next = materialize_selected(after, Some(before))?;
    Ok(file_delta(&previous, next))
}

fn read_disk_file(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

struct FileChange<'a> {
    rel: &'a str,
    target: PathBuf,
    original: Option<Vec<u8>>,
    next: Option<&'a [u8]>,
}

impl FileChange<'_> {
    fn apply(&self, from: Option<&[u8]>, to: Option<&[u8]>) -> Result<()> {
        if read_disk_file(&self.target)?.as_deref() != from {
            return Err(crate::UifumiError::Format(format!(
                "저장 중 외부 편집 충돌: {}",
                self.rel
            )));
        }
        match to {
            Some(bytes) => write_atomic(&self.target, bytes),
            None => Ok(fs::remove_file(&self.target)?),
        }
    }
}

fn apply_changes(changes: &[FileChange<'_>]) -> Result<()> {
    for (i, change) in changes.iter().enumerate() {
        if let Err(err) = change.apply(change.original.as_deref(), change.next) {
            let mut failures = Vec::new();
            for done in changes[..i].iter().rev() {
                if let Err(rollback) = done.apply(done.next, done.original.as_deref()) {
                    failures.push(format!("{} ({rollback})", done.rel));
                }
            }
            if !failures.is_empty() {
                return Err(crate::UifumiError::Format(format!(
                    "{err} · 복구되지 않은 파일: {}",
                    failures.join(", ")
                )));
            }
            return Err(err);
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct SavePolicy {
    pub force_paths: HashSet<String>,
    // The editor may have started editing while a reload advanced the baseline.
    pub conflict_paths: HashSet<String>,
    // An explicit choice in Studio covers only the disk version shown to the user.
    pub expected_disk: BTreeMap<String, Option<String>>,
}

impl SavePolicy {
    pub fn force_only(force_paths: HashSet<String>) -> Self {
        Self {
            force_paths,
            ..Self::default()
        }
    }

    pub fn resolved(&self, path: &str, conflicts: &[SaveConflict]) -> bool {
        conflicts.is_empty()
            || (self.force_paths.contains(path) && !conflicts.iter().any(|c| c.path == path))
    }
}

pub(crate) fn save_delta_files_with_cas(
    workspace_dir: &Path,
    baseline: &mut FileMap,
    delta: &FileDelta,
    policy: &SavePolicy,
    doc: &WorkspaceDocument,
) -> Result<(Vec<String>, Vec<String>, Vec<SaveConflict>)> {
    let mut conflicts = Vec::new();
    let mut changes = Vec::new();
    for (rel, next) in delta {
        let base = baseline.get(rel);
        let forced = policy.force_paths.contains(rel);
        let held = policy.conflict_paths.contains(rel);
        if !forced && !held && base == next.as_ref() {
            continue;
        }
        let safe = crate::codec_charx::sanitize_rel_path(rel)?;
        let target = workspace_dir.join(safe);
        let original = read_disk_file(&target)?;
        let disk = original.as_deref().map(normalize_disk_bytes_for_cas);
        if disk == *next {
            continue;
        }
        let conflict = if forced {
            policy
                .expected_disk
                .get(rel)
                .is_some_and(|expected| expected.as_deref().map(str::as_bytes) != disk.as_deref())
        } else {
            held || disk.as_ref() != base
        };
        if conflict {
            conflicts.push(SaveConflict {
                path: rel.clone(),
                baseline: bytes_to_lossy_text(base.map(Vec::as_slice)),
                ours: bytes_to_lossy_text(next.as_deref()),
                disk: bytes_to_lossy_text(disk.as_deref()),
                disk_deleted: disk.is_none(),
                ours_deleted: next.is_none(),
            });
        } else {
            changes.push(FileChange {
                rel,
                target,
                original,
                next: next.as_deref(),
            });
        }
    }

    if !conflicts.is_empty() {
        changes.retain(|c| policy.force_paths.contains(c.rel));
    } else if delta.contains_key("lorebook/_order.yaml") {
        for item in &doc.lorebook {
            if item.mode == "folder" && !item.file_path.is_empty() {
                let rel = crate::codec_charx::sanitize_rel_path(&item.file_path)?;
                fs::create_dir_all(workspace_dir.join(rel))?;
            }
        }
    }

    changes.sort_by_key(|change| change.next.is_none());
    apply_changes(&changes)?;

    let mut written = Vec::new();
    let mut deleted = Vec::new();
    for change in changes {
        if change.next.is_some() {
            written.push(change.rel.to_owned());
        } else {
            deleted.push(change.rel.to_owned());
        }
    }
    for (rel, next) in delta {
        if policy.resolved(rel, &conflicts) {
            if let Some(bytes) = next {
                baseline.insert(rel.clone(), bytes.clone());
            } else {
                baseline.remove(rel);
            }
        }
    }
    if conflicts.is_empty() {
        for removed in &deleted {
            if let Some((dir, _)) = removed.rsplit_once('/') {
                if (dir.starts_with("lorebook/")
                    && !doc.lorebook.iter().any(|l| l.file_path == dir))
                    || (dir == "onboarding" && doc.onboarding.is_none())
                {
                    let _ = fs::remove_dir(workspace_dir.join(dir));
                }
            }
        }
    }
    Ok((written, deleted, conflicts))
}

fn bytes_to_lossy_text(bytes: Option<&[u8]>) -> String {
    bytes
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default()
}

pub fn save_workspace_incremental(
    workspace_dir: &Path,
    baseline: Option<&FileMap>,
    doc: &WorkspaceDocument,
) -> Result<IncrementalSaveReport> {
    save_workspace_incremental_with_options(workspace_dir, baseline, doc, &HashSet::new())
}

pub fn save_workspace_incremental_with_options(
    workspace_dir: &Path,
    baseline: Option<&FileMap>,
    doc: &WorkspaceDocument,
    force_paths: &HashSet<String>,
) -> Result<IncrementalSaveReport> {
    fs::create_dir_all(workspace_dir)?;
    let mut snapshot = baseline
        .cloned()
        .unwrap_or_else(|| collect_normalized_managed_disk_files(workspace_dir));
    let (delta, document) = if workspace_dir.join("uifumi.yaml").is_file() {
        let disk = super::load_workspace(workspace_dir)?;
        let mut document = doc.clone();
        let mut changes = workspace_changes(&disk, &mut document)?;
        if let Some(previous) = baseline {
            // A supplied snapshot can contain both hand-written and generated bytes.
            let desired = materialize_workspace_files(&document)?;
            for (path, bytes) in file_delta(previous, desired) {
                if let std::collections::btree_map::Entry::Vacant(entry) = changes.entry(path) {
                    let rel = crate::codec_charx::sanitize_rel_path(entry.key())?;
                    if read_normalized_disk_file(workspace_dir, &rel) == bytes {
                        entry.insert(bytes);
                    }
                }
            }
        }
        (changes, document)
    } else {
        let (next, document) = materialize_workspace_with_doc(doc)?;
        (
            file_delta(baseline.unwrap_or(&FileMap::new()), next),
            document,
        )
    };
    let (written, deleted, conflicts) = save_delta_files_with_cas(
        workspace_dir,
        &mut snapshot,
        &delta,
        &SavePolicy::force_only(force_paths.clone()),
        &document,
    )?;
    Ok(IncrementalSaveReport {
        written,
        deleted,
        conflicts,
        document,
        snapshot,
    })
}

pub(crate) fn check_workspace_baselines_clean(
    workspace_dir: &Path,
    baseline: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    let mut diverged = Vec::new();
    for (rel, base_bytes) in baseline {
        let disk_norm = read_normalized_disk_file(workspace_dir, rel);
        if disk_norm.as_ref() != Some(base_bytes) {
            diverged.push(rel.clone());
        }
    }
    diverged
}

pub fn save_workspace(workspace_dir: &Path, doc: &WorkspaceDocument) -> Result<()> {
    let report = save_workspace_incremental(workspace_dir, None, doc)?;
    check_save_conflicts(&report.conflicts)
}

pub(crate) fn check_save_conflicts(conflicts: &[SaveConflict]) -> Result<()> {
    if !conflicts.is_empty() {
        let paths: Vec<_> = conflicts.iter().map(|c| c.path.as_str()).collect();
        return Err(crate::UifumiError::Format(format!(
            "외부 편집 충돌이 있어 작업을 중단했습니다 ({}). 충돌을 먼저 해결한 뒤 다시 실행해 주세요.",
            paths.join(", ")
        )));
    }
    Ok(())
}

// New items may precede existing items in the desired order.
struct ReservedNames {
    used: HashSet<String>,
    unclaimed: HashSet<String>,
}

impl ReservedNames {
    fn new<'a>(paths: impl Iterator<Item = &'a str>) -> Self {
        let used: HashSet<_> = paths
            .filter(|p| !p.is_empty())
            .map(str::to_lowercase)
            .collect();
        Self {
            unclaimed: used.clone(),
            used,
        }
    }

    fn other_names(&mut self, path: &str) -> &mut HashSet<String> {
        let key = path.to_lowercase();
        if self.unclaimed.remove(&key) {
            self.used.remove(&key);
        }
        &mut self.used
    }
}

fn materialize_onboarding(
    files: &mut BTreeMap<String, Vec<u8>>,
    peer: Option<&WorkspaceDocument>,
    normalized: &WorkspaceDocument,
) -> Result<()> {
    let config_changed = peer.is_none_or(|p| match (&p.onboarding, &normalized.onboarding) {
        (None, None) => false,
        (Some(a), Some(b)) => !a.config_eq(b),
        _ => true,
    });
    if config_changed {
        if let Some(ref ob) = normalized.onboarding {
            let yaml = serialize_yaml_safe(&ob.as_config_file_ref())?;
            files.insert("onboarding/config.yaml".into(), yaml.into_bytes());
        }
    }
    let prev_html = peer
        .and_then(|p| p.onboarding.as_ref())
        .map(|o| o.html.as_str())
        .unwrap_or("");
    let next_html = normalized
        .onboarding
        .as_ref()
        .map(|o| o.html.as_str())
        .unwrap_or("");
    if peer.is_none() || prev_html != next_html {
        put_text_if_nonempty(files, "onboarding/index.html", next_html, false);
    }
    let prev_fab = peer
        .and_then(|p| p.onboarding.as_ref())
        .map(|o| o.floating_button_html.as_str())
        .unwrap_or("");
    let next_fab = normalized
        .onboarding
        .as_ref()
        .map(|o| o.floating_button_html.as_str())
        .unwrap_or("");
    if peer.is_none() || prev_fab != next_fab {
        put_text_if_nonempty(files, "onboarding/floating-button.html", next_fab, false);
    }
    Ok(())
}

fn materialize_greetings(
    files: &mut BTreeMap<String, Vec<u8>>,
    greetings: &mut [GreetingItem],
    migrate_legacy_numbered: bool,
) -> Result<()> {
    if greetings.is_empty() {
        return Ok(());
    }
    let mut used = ReservedNames::new(greetings.iter().map(|item| item.file_path.as_str()));
    let mut records = Vec::with_capacity(greetings.len());

    for (idx, g) in greetings.iter_mut().enumerate() {
        if g.id.is_empty() {
            g.id = format!("g_{:03}", idx + 1);
        }
        let base_slug = if !g.title.trim().is_empty() {
            sanitize_slug(&g.title, &g.id)
        } else {
            sanitize_slug(&g.id, &format!("greeting_{}", idx + 1))
        };
        let fname = assign_stable_filename(
            &g.file_path,
            "greetings",
            &base_slug,
            "md",
            &g.id,
            used.other_names(&g.file_path),
            migrate_legacy_numbered,
        );
        let rel = format!("greetings/{fname}");
        g.file_path = rel.clone();
        files.insert(rel, normalize_lf(&g.content).into_bytes());
        records.push(GreetingOrderRecord {
            id: g.id.clone(),
            file: fname,
            title: g.title.clone(),
        });
    }

    let order_yaml = serialize_yaml_safe(&GreetingOrderFile { items: records })?;
    files.insert("greetings/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}

fn materialize_lorebook(
    files: &mut BTreeMap<String, Vec<u8>>,
    lorebook: &mut [LorebookItem],
    migrate_legacy_numbered: bool,
    peer: &[LorebookItem],
) -> Result<()> {
    if lorebook.is_empty() {
        return Ok(());
    }

    let mut folder_dirs: HashMap<String, String> = HashMap::new();
    let mut reserved_dirs = ReservedNames::new(
        lorebook
            .iter()
            .filter(|item| item.mode == "folder")
            .filter_map(|item| item.file_path.strip_prefix("lorebook/")),
    );
    let mut folders = Vec::new();
    let mut folder_counter = 0usize;

    for item in lorebook.iter_mut() {
        if item.mode == "folder" {
            folder_counter += 1;
            let fid = if !item.keys.is_empty() {
                item.keys.clone()
            } else if !item.id.is_empty() {
                item.id.clone()
            } else {
                format!("folder:{}", Uuid::new_v4())
            };
            if item.id.is_empty() {
                item.id = fid.clone();
            }
            if item.keys.is_empty() {
                item.keys = fid.clone();
            }
            let entry_id = if item.id != fid {
                item.id.clone()
            } else {
                String::new()
            };
            let base_slug = sanitize_slug(&item.comment, &format!("folder_{folder_counter}"));
            let existing_dir = item
                .file_path
                .strip_prefix("lorebook/")
                .filter(|d| !d.contains('/'))
                .unwrap_or("");
            let dir_name = assign_stable_dirname(
                existing_dir,
                &base_slug,
                &fid,
                folder_counter,
                reserved_dirs.other_names(existing_dir),
                migrate_legacy_numbered,
            );
            item.file_path = format!("lorebook/{dir_name}");
            folder_dirs.insert(fid.clone(), dir_name.clone());
            folders.push(LoreFolderRecord {
                id: fid,
                entry_id,
                name: item.comment.clone(),
                dir: dir_name,
                insert_order: item.insert_order,
                always_active: item.always_active,
                extra: item.extra.clone(),
            });
        }
    }

    let mut order = Vec::new();
    let mut entry_counter = 0usize;
    let mut reserved_paths = ReservedNames::new(
        lorebook
            .iter()
            .filter(|item| item.mode != "folder")
            .map(|item| item.file_path.as_str()),
    );

    for (index, item) in lorebook.iter_mut().enumerate() {
        if item.mode == "folder" {
            let fid = if !item.keys.is_empty() {
                item.keys.clone()
            } else {
                item.id.clone()
            };
            order.push(format!("folder:{fid}"));
            continue;
        }
        let unchanged = peer.get(index) == Some(item);
        entry_counter += 1;
        if item.id.is_empty() {
            item.id = format!("lore_{:04}", entry_counter);
        }
        let slug = sanitize_slug(&item.comment, &sanitize_slug(&item.id, "entry"));
        let existing = item
            .file_path
            .strip_prefix("lorebook/")
            .and_then(|path| path.rsplit_once('/'))
            .and_then(|(dir, _)| crate::codec_charx::sanitize_rel_path(dir).ok());
        let requested = item.folder_id.as_ref().and_then(|id| folder_dirs.get(id));
        let sub_dir = existing
            .filter(|dir| {
                let first = dir.split('/').next().unwrap_or_default();
                match requested {
                    Some(folder) => folder == first,
                    None => !folder_dirs.values().any(|known| known == first),
                }
            })
            .or_else(|| requested.cloned());

        let dir_prefix = match &sub_dir {
            Some(d) => format!("lorebook/{d}"),
            None => "lorebook".to_string(),
        };
        let fname = assign_stable_filename(
            &item.file_path,
            &dir_prefix,
            &slug,
            "md",
            &item.id,
            reserved_paths.other_names(&item.file_path),
            migrate_legacy_numbered,
        );
        let rel_under_lore = match &sub_dir {
            Some(d) => format!("{d}/{fname}"),
            None => fname,
        };
        let full_rel = format!("lorebook/{rel_under_lore}");
        item.file_path = full_rel.clone();

        if !unchanged {
            let rendered = render_frontmatter(&item.as_frontmatter_ref(), &item.content)?;
            files.insert(full_rel, rendered.into_bytes());
        }
        order.push(rel_under_lore);
    }

    let order_file = LoreOrderFile { folders, order };
    let order_yaml = serialize_yaml_safe(&order_file)?;
    files.insert("lorebook/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}

fn materialize_lua(
    files: &mut BTreeMap<String, Vec<u8>>,
    triggers: &mut [LuaTriggerItem],
    migrate_legacy_numbered: bool,
) -> Result<()> {
    if triggers.is_empty() {
        return Ok(());
    }
    let mut used = ReservedNames::new(triggers.iter().map(|item| item.file_path.as_str()));
    let mut records = Vec::with_capacity(triggers.len());

    for (idx, item) in triggers.iter_mut().enumerate() {
        if item.id.is_empty() {
            item.id = format!("lua_{:03}", idx + 1);
        }
        if item.trigger_id.is_empty() {
            item.trigger_id = item.id.clone();
        }
        if item.event.is_empty() {
            item.event = "start".into();
        }
        let slug = sanitize_slug(&item.name, &sanitize_slug(&item.id, "script"));
        let fname = assign_stable_filename(
            &item.file_path,
            "scripts/lua",
            &slug,
            "lua",
            &item.id,
            used.other_names(&item.file_path),
            migrate_legacy_numbered,
        );
        let rel = format!("scripts/lua/{fname}");
        item.file_path = rel.clone();
        files.insert(rel, normalize_lf(&item.content).into_bytes());
        records.push(LuaOrderRecord {
            id: item.id.clone(),
            file: fname,
            name: item.name.clone(),
            event: item.event.clone(),
            trigger_id: item.trigger_id.clone(),
            low_level_access: item.low_level_access,
            conditions: item.conditions.clone(),
            extra: item.extra.clone(),
        });
    }

    let order_yaml = serialize_yaml_safe(&LuaOrderFile { triggers: records })?;
    files.insert("scripts/lua/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}

fn materialize_regex(
    files: &mut BTreeMap<String, Vec<u8>>,
    scripts: &mut [RegexItem],
    migrate_legacy_numbered: bool,
    peer: &[RegexItem],
) -> Result<()> {
    if scripts.is_empty() {
        return Ok(());
    }
    let mut used = ReservedNames::new(scripts.iter().map(|item| item.file_path.as_str()));
    let mut order = Vec::with_capacity(scripts.len());

    for (idx, item) in scripts.iter_mut().enumerate() {
        let unchanged = peer.get(idx) == Some(item);
        if item.id.is_empty() {
            item.id = format!("rx_{:03}", idx + 1);
        }
        let slug = sanitize_slug(&item.comment, &sanitize_slug(&item.id, "rule"));
        let fname = assign_stable_filename(
            &item.file_path,
            "scripts/regex",
            &slug,
            "yaml",
            &item.id,
            used.other_names(&item.file_path),
            migrate_legacy_numbered,
        );
        let rel = format!("scripts/regex/{fname}");
        item.file_path = rel.clone();
        if !unchanged {
            let yaml = serialize_yaml_safe(&item.as_file_ref())?;
            files.insert(rel, yaml.into_bytes());
        }
        order.push(fname);
    }

    let order_yaml = serialize_yaml_safe(&SimpleOrderFile { order })?;
    files.insert("scripts/regex/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}

fn materialize_triggers(files: &mut BTreeMap<String, Vec<u8>>, triggers: &[Value]) -> Result<()> {
    let has_non_slot = triggers.iter().any(|t| {
        t.as_object()
            .and_then(|o| o.get(LUA_TRIGGER_SLOT_KEY))
            .is_none()
    });
    if !has_non_slot {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(triggers)?;
    files.insert("scripts/triggers.json".into(), bytes);
    Ok(())
}

fn materialize_prompts(
    files: &mut BTreeMap<String, Vec<u8>>,
    prompts: &mut [PromptBlockItem],
    migrate_legacy_numbered: bool,
    peer: &[PromptBlockItem],
) -> Result<()> {
    if prompts.is_empty() {
        return Ok(());
    }
    let mut used = ReservedNames::new(prompts.iter().map(|item| item.file_path.as_str()));
    let mut order = Vec::with_capacity(prompts.len());

    for (idx, p) in prompts.iter_mut().enumerate() {
        let unchanged = peer.get(idx) == Some(p);
        if p.id.is_empty() {
            p.id = format!("prompt_{:03}", idx + 1);
        }
        let label = p
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&p.id);
        let slug = sanitize_slug(&format!("{}_{label}", p.block_type), &p.id);
        let fname = assign_stable_filename(
            &p.file_path,
            "prompts",
            &slug,
            "md",
            &p.id,
            used.other_names(&p.file_path),
            migrate_legacy_numbered,
        );
        let rel = format!("prompts/{fname}");
        p.file_path = rel.clone();
        if !unchanged {
            let rendered = render_frontmatter(&p.as_frontmatter_ref(), &p.text)?;
            files.insert(rel, rendered.into_bytes());
        }
        order.push(fname);
    }

    let order_yaml = serialize_yaml_safe(&SimpleOrderFile { order })?;
    files.insert("prompts/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_disk_change_restores_prior_writes_byte_for_byte() {
        let stage = tempfile::tempdir().unwrap();
        let original = b"\xef\xbb\xbfline\r\n";
        let path = stage.path().join("description.md");
        let later = stage.path().join("first-message.md");
        fs::write(&path, original).unwrap();
        let changes = [
            FileChange {
                rel: "description.md",
                target: path.clone(),
                original: Some(original.to_vec()),
                next: Some(b"new"),
            },
            FileChange {
                rel: "first-message.md",
                target: later.clone(),
                original: None,
                next: Some(b"new"),
            },
        ];
        fs::write(&later, b"external").unwrap();
        let err = apply_changes(&changes).unwrap_err();
        assert!(err.to_string().contains("first-message.md"));
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read(later).unwrap(), b"external");
    }
}
