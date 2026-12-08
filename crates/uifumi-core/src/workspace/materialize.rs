use crate::{
    codec_charx::normalize_zip_path,
    frontmatter::{normalize_lf, render_frontmatter, serialize_yaml_safe},
    workspace::{
        model::{
            ArtifactKind, GreetingItem, GreetingOrderFile, GreetingOrderRecord,
            IncrementalSaveReport, LoreFolderRecord, LoreOrderFile, LorebookItem, LuaOrderFile,
            LuaOrderRecord, LuaTriggerItem, PromptBlockItem, RawSidecar, RegexItem, RootTextField,
            SaveConflict, SimpleOrderFile, WorkspaceDocument, WorkspacePatch,
            WORKSPACE_FORMAT_VERSION,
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

pub(crate) fn load_raw_sidecar(workspace_dir: &Path) -> Result<RawSidecar> {
    let p = workspace_dir.join(".uifumi").join("raw.json");
    match fs::read_to_string(&p) {
        Ok(raw) => Ok(serde_json::from_str(&raw)?),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(RawSidecar::default()),
        Err(err) => Err(err.into()),
    }
}

pub fn read_raw_sidecar(workspace_dir: &Path) -> RawSidecar {
    load_raw_sidecar(workspace_dir).unwrap_or_default()
}

pub fn write_raw_sidecar(workspace_dir: &Path, raw: &RawSidecar) -> Result<()> {
    let p = workspace_dir.join(".uifumi").join("raw.json");
    let bytes = serde_json::to_vec_pretty(raw)?;
    write_atomic(&p, &bytes)
}

pub fn materialize_workspace_with_doc(
    doc: &WorkspaceDocument,
) -> Result<(BTreeMap<String, Vec<u8>>, WorkspaceDocument)> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut normalized = doc.clone();
    let migrate_legacy_numbered = normalized
        .manifest
        .format_version
        .is_some_and(|v| v < WORKSPACE_FORMAT_VERSION);

    normalized.manifest.kind = Some(normalized.kind);
    normalized.manifest.format_version = Some(WORKSPACE_FORMAT_VERSION);
    let manifest_yaml = serialize_yaml_safe(&normalized.manifest)?;
    files.insert("uifumi.yaml".into(), manifest_yaml.into_bytes());

    match normalized.kind {
        ArtifactKind::Charx => {
            put_text_if_nonempty(&mut files, "description.md", &normalized.description, true);
            put_text_if_nonempty(
                &mut files,
                "first-message.md",
                &normalized.first_message,
                true,
            );
            put_text_if_nonempty(&mut files, "global-note.md", &normalized.global_note, false);
            put_text_if_nonempty(
                &mut files,
                "creator-notes.md",
                &normalized.creator_notes,
                false,
            );
            put_text_if_nonempty(
                &mut files,
                "example-message.md",
                &normalized.example_message,
                false,
            );
            put_text_if_nonempty(&mut files, "variables.txt", &normalized.variables, false);
            put_text_if_nonempty(&mut files, "toggles.txt", &normalized.toggles, false);
            put_text_if_nonempty(
                &mut files,
                "styles/background.html",
                &normalized.background_html,
                false,
            );
            materialize_greetings(
                &mut files,
                &mut normalized.greetings,
                migrate_legacy_numbered,
            )?;
            materialize_lorebook(
                &mut files,
                &mut normalized.lorebook,
                migrate_legacy_numbered,
            )?;
            materialize_lua(
                &mut files,
                &mut normalized.lua_triggers,
                migrate_legacy_numbered,
            )?;
            materialize_regex(
                &mut files,
                &mut normalized.regex_scripts,
                migrate_legacy_numbered,
            )?;
            materialize_triggers(&mut files, &normalized.trigger_scripts)?;
        }
        ArtifactKind::Risum => {
            put_text_if_nonempty(&mut files, "description.md", &normalized.description, true);
            put_text_if_nonempty(&mut files, "variables.txt", &normalized.variables, false);
            put_text_if_nonempty(&mut files, "toggles.txt", &normalized.toggles, false);
            put_text_if_nonempty(
                &mut files,
                "styles/background.html",
                &normalized.background_html,
                false,
            );
            materialize_lorebook(
                &mut files,
                &mut normalized.lorebook,
                migrate_legacy_numbered,
            )?;
            materialize_lua(
                &mut files,
                &mut normalized.lua_triggers,
                migrate_legacy_numbered,
            )?;
            materialize_regex(
                &mut files,
                &mut normalized.regex_scripts,
                migrate_legacy_numbered,
            )?;
            materialize_triggers(&mut files, &normalized.trigger_scripts)?;
        }
        ArtifactKind::Risup => {
            put_text_if_nonempty(&mut files, "main-prompt.md", &normalized.description, false);
            put_text_if_nonempty(
                &mut files,
                "jailbreak.md",
                &normalized.first_message,
                false,
            );
            put_text_if_nonempty(&mut files, "global-note.md", &normalized.global_note, false);
            put_text_if_nonempty(&mut files, "toggles.txt", &normalized.toggles, true);
            put_text_if_nonempty(&mut files, "variables.txt", &normalized.variables, true);
            materialize_prompts(&mut files, &mut normalized.prompts, migrate_legacy_numbered)?;
            materialize_regex(
                &mut files,
                &mut normalized.regex_scripts,
                migrate_legacy_numbered,
            )?;
        }
    }

    if let Some(ref profiles) = normalized.illustration_profiles {
        let mut json_text = serde_json::to_string_pretty(profiles)?;
        json_text.push('\n');
        files.insert("illustration-profiles.json".into(), json_text.into_bytes());
    }
    if let Some(ref guide) = normalized.translation_guide {
        let mut json_text = serde_json::to_string_pretty(guide)?;
        json_text.push('\n');
        files.insert("translation-guide.json".into(), json_text.into_bytes());
    }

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
        "main-prompt.md",
        "jailbreak.md",
        "global-note.md",
        "creator-notes.md",
        "example-message.md",
        "variables.txt",
        "toggles.txt",
        "styles/background.html",
        "scripts/triggers.json",
        "illustration-profiles.json",
        "translation-guide.json",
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
        if ft.is_dir() {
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

fn prune_empty_dirs_under(dir: &Path, keep_dirs: &HashSet<PathBuf>, depth: usize) {
    if depth > MAX_MANAGED_WALK_DEPTH || !dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            prune_empty_dirs_under(&entry.path(), keep_dirs, depth + 1);
        }
    }
    if !keep_dirs.contains(dir) {
        let is_empty = fs::read_dir(dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let _ = fs::remove_dir(dir);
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
    let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    fs::read(&target)
        .ok()
        .map(|b| normalize_disk_bytes_for_cas(&b))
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

pub(crate) fn try_render_fast_patch_files(
    doc_before: &WorkspaceDocument,
    doc_after: &WorkspaceDocument,
    patches: &[WorkspacePatch],
) -> Result<Option<BTreeMap<String, Option<Vec<u8>>>>> {
    if patches.is_empty()
        || doc_before
            .manifest
            .format_version
            .is_some_and(|v| v < WORKSPACE_FORMAT_VERSION)
        || doc_before.kind != doc_after.kind
    {
        return Ok(None);
    }

    let mut delta: BTreeMap<String, Option<Vec<u8>>> = BTreeMap::new();
    for patch in patches {
        match patch {
            WorkspacePatch::SetManifest { .. } => {
                let mut m = doc_after.manifest.clone();
                m.kind = Some(doc_after.kind);
                m.format_version = Some(WORKSPACE_FORMAT_VERSION);
                let yaml = serialize_yaml_safe(&m)?;
                delta.insert("uifumi.yaml".into(), Some(yaml.into_bytes()));
            }
            WorkspacePatch::SetRootField { field, .. } => {
                let mapped: Option<(&'static str, &str, bool)> = match (doc_after.kind, field) {
                    (ArtifactKind::Charx, RootTextField::Description) => {
                        Some(("description.md", &doc_after.description, true))
                    }
                    (ArtifactKind::Charx, RootTextField::FirstMessage) => {
                        Some(("first-message.md", &doc_after.first_message, true))
                    }
                    (ArtifactKind::Charx, RootTextField::GlobalNote) => {
                        Some(("global-note.md", &doc_after.global_note, false))
                    }
                    (ArtifactKind::Charx, RootTextField::CreatorNotes) => {
                        Some(("creator-notes.md", &doc_after.creator_notes, false))
                    }
                    (ArtifactKind::Charx, RootTextField::ExampleMessage) => {
                        Some(("example-message.md", &doc_after.example_message, false))
                    }
                    (ArtifactKind::Charx, RootTextField::Variables) => {
                        Some(("variables.txt", &doc_after.variables, false))
                    }
                    (ArtifactKind::Charx, RootTextField::Toggles) => {
                        Some(("toggles.txt", &doc_after.toggles, false))
                    }
                    (ArtifactKind::Charx, RootTextField::BackgroundHtml) => {
                        Some(("styles/background.html", &doc_after.background_html, false))
                    }
                    (ArtifactKind::Risum, RootTextField::Description) => {
                        Some(("description.md", &doc_after.description, true))
                    }
                    (ArtifactKind::Risum, RootTextField::Variables) => {
                        Some(("variables.txt", &doc_after.variables, false))
                    }
                    (ArtifactKind::Risum, RootTextField::Toggles) => {
                        Some(("toggles.txt", &doc_after.toggles, false))
                    }
                    (ArtifactKind::Risum, RootTextField::BackgroundHtml) => {
                        Some(("styles/background.html", &doc_after.background_html, false))
                    }
                    (ArtifactKind::Risup, RootTextField::Description) => {
                        Some(("main-prompt.md", &doc_after.description, false))
                    }
                    (ArtifactKind::Risup, RootTextField::FirstMessage) => {
                        Some(("jailbreak.md", &doc_after.first_message, false))
                    }
                    (ArtifactKind::Risup, RootTextField::GlobalNote) => {
                        Some(("global-note.md", &doc_after.global_note, false))
                    }
                    (ArtifactKind::Risup, RootTextField::Toggles) => {
                        Some(("toggles.txt", &doc_after.toggles, true))
                    }
                    (ArtifactKind::Risup, RootTextField::Variables) => {
                        Some(("variables.txt", &doc_after.variables, true))
                    }
                    _ => None,
                };
                if let Some((rel, content, keep_if_empty)) = mapped {
                    let lf = normalize_lf(content);
                    if !keep_if_empty && lf.is_empty() {
                        delta.insert(rel.to_string(), None);
                    } else {
                        delta.insert(rel.to_string(), Some(lf.into_bytes()));
                    }
                }
            }
            WorkspacePatch::SetIllustrationProfiles { .. } => {
                if let Some(ref profiles) = doc_after.illustration_profiles {
                    let mut json_text = serde_json::to_string_pretty(profiles)?;
                    json_text.push('\n');
                    delta.insert("illustration-profiles.json".into(), Some(json_text.into_bytes()));
                } else {
                    delta.insert("illustration-profiles.json".into(), None);
                }
            }
            WorkspacePatch::SetTranslationGuide { .. } => {
                if let Some(ref guide) = doc_after.translation_guide {
                    let mut json_text = serde_json::to_string_pretty(guide)?;
                    json_text.push('\n');
                    delta.insert("translation-guide.json".into(), Some(json_text.into_bytes()));
                } else {
                    delta.insert("translation-guide.json".into(), None);
                }
            }
            WorkspacePatch::UpsertGreeting { index, .. } => {
                let (Some(before), Some(after)) =
                    (doc_before.greetings.get(*index), doc_after.greetings.get(*index))
                else {
                    return Ok(None);
                };
                if before.file_path.is_empty()
                    || before.file_path != after.file_path
                    || before.id != after.id
                    || before.title != after.title
                {
                    return Ok(None);
                }
                delta.insert(
                    after.file_path.clone(),
                    Some(normalize_lf(&after.content).into_bytes()),
                );
            }
            WorkspacePatch::UpsertLorebookItem { index, .. } => {
                let (Some(before), Some(after)) =
                    (doc_before.lorebook.get(*index), doc_after.lorebook.get(*index))
                else {
                    return Ok(None);
                };
                if before.mode == "folder"
                    || after.mode == "folder"
                    || before.file_path.is_empty()
                    || before.file_path != after.file_path
                    || before.id != after.id
                    || before.folder_id != after.folder_id
                    || before.comment != after.comment
                {
                    return Ok(None);
                }
                let rendered = render_frontmatter(&after.as_frontmatter_ref(), &after.content)?;
                delta.insert(after.file_path.clone(), Some(rendered.into_bytes()));
            }
            WorkspacePatch::UpsertLuaTrigger { index, .. } => {
                let (Some(before), Some(after)) = (
                    doc_before.lua_triggers.get(*index),
                    doc_after.lua_triggers.get(*index),
                ) else {
                    return Ok(None);
                };
                if before.file_path.is_empty()
                    || before.file_path != after.file_path
                    || before.id != after.id
                    || before.name != after.name
                    || before.event != after.event
                    || before.trigger_id != after.trigger_id
                    || before.low_level_access != after.low_level_access
                    || before.conditions != after.conditions
                    || before.extra != after.extra
                {
                    return Ok(None);
                }
                delta.insert(
                    after.file_path.clone(),
                    Some(normalize_lf(&after.content).into_bytes()),
                );
            }
            WorkspacePatch::UpsertRegexScript { index, .. } => {
                let (Some(before), Some(after)) = (
                    doc_before.regex_scripts.get(*index),
                    doc_after.regex_scripts.get(*index),
                ) else {
                    return Ok(None);
                };
                if before.file_path.is_empty()
                    || before.file_path != after.file_path
                    || before.id != after.id
                    || before.comment != after.comment
                {
                    return Ok(None);
                }
                let yaml = serialize_yaml_safe(&after.as_file_ref())?;
                delta.insert(after.file_path.clone(), Some(yaml.into_bytes()));
            }
            WorkspacePatch::UpsertPromptBlock { index, .. } => {
                let (Some(before), Some(after)) =
                    (doc_before.prompts.get(*index), doc_after.prompts.get(*index))
                else {
                    return Ok(None);
                };
                if before.file_path.is_empty()
                    || before.file_path != after.file_path
                    || before.id != after.id
                    || before.block_type != after.block_type
                    || before.name != after.name
                {
                    return Ok(None);
                }
                let rendered = render_frontmatter(&after.as_frontmatter_ref(), &after.text)?;
                delta.insert(after.file_path.clone(), Some(rendered.into_bytes()));
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(delta))
}

pub(crate) fn save_delta_files_with_cas(
    workspace_dir: &Path,
    baseline: &mut BTreeMap<String, Vec<u8>>,
    delta: &BTreeMap<String, Option<Vec<u8>>>,
    force_paths: &HashSet<String>,
) -> Result<(Vec<String>, Vec<String>, Vec<SaveConflict>)> {
    fs::create_dir_all(workspace_dir)?;
    let mut conflicts = Vec::new();
    let mut pending_writes: Vec<(&String, &Vec<u8>)> = Vec::new();
    let mut pending_deletes: Vec<(&String, bool)> = Vec::new();
    let mut synced_writes: Vec<(&String, &Vec<u8>)> = Vec::new();

    for (rel, next_opt) in delta {
        let base_opt = baseline.get(rel);
        let forced = force_paths.contains(rel);

        match next_opt {
            Some(bytes) => {
                if base_opt == Some(bytes) {
                    continue;
                }
                if !forced {
                    let disk_norm = read_normalized_disk_file(workspace_dir, rel);
                    if disk_norm.as_ref() == Some(bytes) {
                        synced_writes.push((rel, bytes));
                        continue;
                    }
                    let disk_matches_base = match (&disk_norm, base_opt) {
                        (Some(d), Some(b)) => d == b,
                        (None, None) => true,
                        _ => false,
                    };
                    if !disk_matches_base {
                        conflicts.push(SaveConflict {
                            path: rel.clone(),
                            baseline: bytes_to_lossy_text(base_opt.map(Vec::as_slice)),
                            ours: bytes_to_lossy_text(Some(bytes.as_slice())),
                            disk: bytes_to_lossy_text(disk_norm.as_deref()),
                            disk_deleted: disk_norm.is_none(),
                            ours_deleted: false,
                        });
                        continue;
                    }
                }
                pending_writes.push((rel, bytes));
            }
            None => {
                let Some(base_bytes) = base_opt else {
                    continue;
                };
                if !forced {
                    let disk_norm = read_normalized_disk_file(workspace_dir, rel);
                    match disk_norm {
                        None => {
                            pending_deletes.push((rel, false));
                            continue;
                        }
                        Some(ref d) if d != base_bytes => {
                            conflicts.push(SaveConflict {
                                path: rel.clone(),
                                baseline: bytes_to_lossy_text(Some(base_bytes.as_slice())),
                                ours: String::new(),
                                disk: bytes_to_lossy_text(Some(d.as_slice())),
                                disk_deleted: false,
                                ours_deleted: true,
                            });
                            continue;
                        }
                        Some(_) => {}
                    }
                }
                pending_deletes.push((rel, true));
            }
        }
    }

    let only_forced = !conflicts.is_empty();
    let mut written = Vec::new();
    let mut deleted = Vec::new();

    if !only_forced {
        for (rel, bytes) in synced_writes {
            baseline.insert(rel.clone(), bytes.clone());
        }
    }

    for (rel, bytes) in pending_writes {
        if only_forced && !force_paths.contains(rel) {
            continue;
        }
        let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        write_atomic(&target, bytes)?;
        baseline.insert(rel.clone(), bytes.clone());
        written.push(rel.clone());
    }

    for (rel, remove_from_disk) in pending_deletes {
        if only_forced && !force_paths.contains(rel) {
            continue;
        }
        if remove_from_disk {
            let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Err(err) = fs::remove_file(&target) {
                if err.kind() != ErrorKind::NotFound {
                    return Err(err.into());
                }
            }
        }
        baseline.remove(rel);
        deleted.push(rel.clone());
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
    baseline: Option<&BTreeMap<String, Vec<u8>>>,
    doc: &WorkspaceDocument,
) -> Result<IncrementalSaveReport> {
    save_workspace_incremental_with_options(workspace_dir, baseline, doc, &HashSet::new())
}

pub fn save_workspace_incremental_with_options(
    workspace_dir: &Path,
    baseline: Option<&BTreeMap<String, Vec<u8>>>,
    doc: &WorkspaceDocument,
    force_paths: &HashSet<String>,
) -> Result<IncrementalSaveReport> {
    fs::create_dir_all(workspace_dir)?;
    let (next_map, normalized_doc) = materialize_workspace_with_doc(doc)?;

    let mut written = Vec::new();
    let mut deleted = Vec::new();
    let mut conflicts = Vec::new();
    let mut result_snapshot = baseline.cloned().unwrap_or_else(|| next_map.clone());

    if let Some(prev_map) = baseline {
        let mut pending_writes: Vec<(&String, &Vec<u8>)> = Vec::new();
        let mut pending_deletes: Vec<(&String, bool)> = Vec::new();
        let mut synced_writes: Vec<(&String, &Vec<u8>)> = Vec::new();

        for (rel, bytes) in &next_map {
            let base_opt = prev_map.get(rel);
            if base_opt == Some(bytes) {
                continue;
            }
            let forced = force_paths.contains(rel);
            if !forced {
                let disk_norm = read_normalized_disk_file(workspace_dir, rel);
                if disk_norm.as_ref() == Some(bytes) {
                    synced_writes.push((rel, bytes));
                    continue;
                }
                let disk_matches_base = match (&disk_norm, base_opt) {
                    (Some(d), Some(b)) => d == b,
                    (None, None) => true,
                    _ => false,
                };
                if !disk_matches_base {
                    conflicts.push(SaveConflict {
                        path: rel.clone(),
                        baseline: bytes_to_lossy_text(base_opt.map(Vec::as_slice)),
                        ours: bytes_to_lossy_text(Some(bytes.as_slice())),
                        disk: bytes_to_lossy_text(disk_norm.as_deref()),
                        disk_deleted: disk_norm.is_none(),
                        ours_deleted: false,
                    });
                    continue;
                }
            }
            pending_writes.push((rel, bytes));
        }

        for (rel, base_bytes) in prev_map {
            if next_map.contains_key(rel) {
                continue;
            }
            let forced = force_paths.contains(rel);
            if !forced {
                let disk_norm = read_normalized_disk_file(workspace_dir, rel);
                match disk_norm {
                    None => {
                        pending_deletes.push((rel, false));
                        continue;
                    }
                    Some(ref d) if d != base_bytes => {
                        conflicts.push(SaveConflict {
                            path: rel.clone(),
                            baseline: bytes_to_lossy_text(Some(base_bytes.as_slice())),
                            ours: String::new(),
                            disk: bytes_to_lossy_text(Some(d.as_slice())),
                            disk_deleted: false,
                            ours_deleted: true,
                        });
                        continue;
                    }
                    Some(_) => {}
                }
            }
            pending_deletes.push((rel, true));
        }

        let only_forced = !conflicts.is_empty();
        if !only_forced {
            for (rel, bytes) in synced_writes {
                result_snapshot.insert(rel.clone(), bytes.clone());
            }
        }

        let mut active_lore_dirs: HashSet<PathBuf> = HashSet::new();
        if !only_forced {
            for item in &normalized_doc.lorebook {
                if item.mode == "folder" && !item.file_path.is_empty() {
                    let dir_path = workspace_dir
                        .join(item.file_path.replace('/', std::path::MAIN_SEPARATOR_STR));
                    fs::create_dir_all(&dir_path)?;
                    active_lore_dirs.insert(dir_path);
                }
            }
        }

        for (rel, bytes) in pending_writes {
            if only_forced && !force_paths.contains(rel) {
                continue;
            }
            let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            write_atomic(&target, bytes)?;
            result_snapshot.insert(rel.clone(), bytes.clone());
            written.push(rel.clone());
        }

        for (rel, remove_from_disk) in pending_deletes {
            if only_forced && !force_paths.contains(rel) {
                continue;
            }
            if remove_from_disk {
                let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if let Err(err) = fs::remove_file(&target) {
                    if err.kind() != ErrorKind::NotFound {
                        return Err(err.into());
                    }
                }
            }
            result_snapshot.remove(rel);
            deleted.push(rel.clone());
        }

        if !deleted.is_empty() && !only_forced {
            for rel_dir in [
                "greetings",
                "lorebook",
                "scripts/lua",
                "scripts/regex",
                "prompts",
            ] {
                let dir = workspace_dir.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
                prune_empty_dirs_under(&dir, &active_lore_dirs, 0);
            }
        }
    } else {
        let mut active_lore_dirs: HashSet<PathBuf> = HashSet::new();
        for item in &normalized_doc.lorebook {
            if item.mode == "folder" && !item.file_path.is_empty() {
                let dir_path =
                    workspace_dir.join(item.file_path.replace('/', std::path::MAIN_SEPARATOR_STR));
                fs::create_dir_all(&dir_path)?;
                active_lore_dirs.insert(dir_path);
            }
        }

        let disk_map = collect_managed_disk_files(workspace_dir);
        for (rel, bytes) in &next_map {
            if disk_map.get(rel) != Some(bytes) {
                let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                write_atomic(&target, bytes)?;
                written.push(rel.clone());
            }
        }
        for rel in disk_map.keys() {
            if !next_map.contains_key(rel) {
                let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if let Err(err) = fs::remove_file(&target) {
                    if err.kind() != ErrorKind::NotFound {
                        return Err(err.into());
                    }
                }
                deleted.push(rel.clone());
            }
        }

        if !deleted.is_empty() {
            for rel_dir in [
                "greetings",
                "lorebook",
                "scripts/lua",
                "scripts/regex",
                "prompts",
            ] {
                let dir = workspace_dir.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
                prune_empty_dirs_under(&dir, &active_lore_dirs, 0);
            }
        }
    }

    Ok(IncrementalSaveReport {
        written,
        deleted,
        conflicts,
        document: normalized_doc,
        snapshot: result_snapshot,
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
    save_workspace_incremental(workspace_dir, None, doc)?;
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
    let mut used = HashSet::new();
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
            &mut used,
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
) -> Result<()> {
    if lorebook.is_empty() {
        return Ok(());
    }

    let mut folder_dirs: HashMap<String, String> = HashMap::new();
    let mut used_folder_dirs_lower: HashSet<String> = HashSet::new();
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
                &mut used_folder_dirs_lower,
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
    let mut used_paths_lower: HashSet<String> = HashSet::new();

    for item in lorebook.iter_mut() {
        if item.mode == "folder" {
            let fid = if !item.keys.is_empty() {
                item.keys.clone()
            } else {
                item.id.clone()
            };
            order.push(format!("folder:{fid}"));
            continue;
        }
        entry_counter += 1;
        if item.id.is_empty() {
            item.id = format!("lore_{:04}", entry_counter);
        }
        let slug = sanitize_slug(&item.comment, &sanitize_slug(&item.id, "entry"));
        let sub_dir = item
            .folder_id
            .as_ref()
            .and_then(|fid| folder_dirs.get(fid))
            .cloned();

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
            &mut used_paths_lower,
            migrate_legacy_numbered,
        );
        let rel_under_lore = match &sub_dir {
            Some(d) => format!("{d}/{fname}"),
            None => fname,
        };
        let full_rel = format!("lorebook/{rel_under_lore}");
        item.file_path = full_rel.clone();

        let rendered = render_frontmatter(&item.as_frontmatter_ref(), &item.content)?;
        files.insert(full_rel, rendered.into_bytes());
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
    let mut used = HashSet::new();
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
            &mut used,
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
) -> Result<()> {
    if scripts.is_empty() {
        return Ok(());
    }
    let mut used = HashSet::new();
    let mut order = Vec::with_capacity(scripts.len());

    for (idx, item) in scripts.iter_mut().enumerate() {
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
            &mut used,
            migrate_legacy_numbered,
        );
        let rel = format!("scripts/regex/{fname}");
        item.file_path = rel.clone();
        let yaml = serialize_yaml_safe(&item.as_file_ref())?;
        files.insert(rel, yaml.into_bytes());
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
) -> Result<()> {
    if prompts.is_empty() {
        return Ok(());
    }
    let mut used = HashSet::new();
    let mut order = Vec::with_capacity(prompts.len());

    for (idx, p) in prompts.iter_mut().enumerate() {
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
            &mut used,
            migrate_legacy_numbered,
        );
        let rel = format!("prompts/{fname}");
        p.file_path = rel.clone();
        let rendered = render_frontmatter(&p.as_frontmatter_ref(), &p.text)?;
        files.insert(rel, rendered.into_bytes());
        order.push(fname);
    }

    let order_yaml = serialize_yaml_safe(&SimpleOrderFile { order })?;
    files.insert("prompts/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}
