use crate::{
    codec_charx::normalize_zip_path,
    frontmatter::{
        deserialize_yaml_safe, normalize_lf, parse_frontmatter_with_flag, render_frontmatter,
        serialize_yaml_safe,
    },
    workspace::{
        model::{
            ArtifactKind, AssetEntry, GreetingItem, GreetingOrderFile, GreetingOrderRecord,
            IncrementalSaveReport, LoreFolderRecord, LoreFrontmatter, LoreOrderFile, LorebookItem,
            LuaOrderFile, LuaOrderRecord, LuaTriggerItem, PromptBlockItem, PromptFrontmatter,
            RawSidecar, RegexItem, SimpleOrderFile, WorkspaceDocument, WorkspaceManifest,
            WORKSPACE_FORMAT_VERSION,
        },
        slug::{
            assign_stable_filename, is_legacy_numbered_stem, sanitize_slug, short_id_token,
            write_atomic,
        },
        triggers::LUA_TRIGGER_SLOT_KEY,
    },
    Result, UifumiError,
};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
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
    if !keep_if_empty && lf.trim().is_empty() {
        return;
    }
    files.insert(rel.to_string(), lf.into_bytes());
}

fn read_text_opt(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| normalize_lf(&s))
        .unwrap_or_default()
}

pub fn read_raw_sidecar(workspace_dir: &Path) -> RawSidecar {
    let p = workspace_dir.join(".uifumi").join("raw.json");
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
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
            materialize_greetings(&mut files, &mut normalized.greetings)?;
            materialize_lorebook(&mut files, &mut normalized.lorebook)?;
            materialize_lua(&mut files, &mut normalized.lua_triggers)?;
            materialize_regex(&mut files, &mut normalized.regex_scripts)?;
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
            materialize_lorebook(&mut files, &mut normalized.lorebook)?;
            materialize_lua(&mut files, &mut normalized.lua_triggers)?;
            materialize_regex(&mut files, &mut normalized.regex_scripts)?;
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
            materialize_prompts(&mut files, &mut normalized.prompts)?;
            materialize_regex(&mut files, &mut normalized.regex_scripts)?;
        }
    }

    Ok((files, normalized))
}

pub fn materialize_workspace_files(doc: &WorkspaceDocument) -> Result<BTreeMap<String, Vec<u8>>> {
    let (files, _) = materialize_workspace_with_doc(doc)?;
    Ok(files)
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
            collect_all_files_recursive(workspace_dir, &dir, &mut out);
        }
    }
    out
}

fn collect_all_files_recursive(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            collect_all_files_recursive(root, &path, out);
        } else if path.is_file() {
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

fn prune_empty_dirs_under(dir: &Path, keep_dirs: &HashSet<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(|e| e.ok()) {
            let p = entry.path();
            if p.is_dir() {
                prune_empty_dirs_under(&p, keep_dirs);
            }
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

pub fn save_workspace_incremental(
    workspace_dir: &Path,
    baseline: Option<&BTreeMap<String, Vec<u8>>>,
    doc: &WorkspaceDocument,
) -> Result<IncrementalSaveReport> {
    fs::create_dir_all(workspace_dir)?;
    let (next_map, normalized_doc) = materialize_workspace_with_doc(doc)?;

    let mut active_lore_dirs: HashSet<PathBuf> = HashSet::new();
    for item in &normalized_doc.lorebook {
        if item.mode == "folder" && !item.file_path.is_empty() {
            let dir_path =
                workspace_dir.join(item.file_path.replace('/', std::path::MAIN_SEPARATOR_STR));
            fs::create_dir_all(&dir_path)?;
            active_lore_dirs.insert(dir_path);
        }
    }

    let mut written = Vec::new();
    let mut deleted = Vec::new();

    if let Some(prev_map) = baseline {
        for (rel, bytes) in &next_map {
            if prev_map.get(rel) != Some(bytes) {
                let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                write_atomic(&target, bytes)?;
                written.push(rel.clone());
            }
        }
        for rel in prev_map.keys() {
            if !next_map.contains_key(rel) {
                let target = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if target.exists() {
                    let _ = fs::remove_file(&target);
                }
                deleted.push(rel.clone());
            }
        }
    } else {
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
                if target.exists() {
                    let _ = fs::remove_file(&target);
                }
                deleted.push(rel.clone());
            }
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
            prune_empty_dirs_under(&dir, &active_lore_dirs);
        }
    }

    Ok(IncrementalSaveReport {
        written,
        deleted,
        document: normalized_doc,
        snapshot: next_map,
    })
}

pub fn save_workspace(workspace_dir: &Path, doc: &WorkspaceDocument) -> Result<()> {
    save_workspace_incremental(workspace_dir, None, doc)?;
    Ok(())
}

fn materialize_greetings(
    files: &mut BTreeMap<String, Vec<u8>>,
    greetings: &mut [GreetingItem],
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
            let dir_name = if !existing_dir.is_empty()
                && !is_legacy_numbered_stem(existing_dir)
                && (existing_dir == base_slug
                    || existing_dir.starts_with(&format!("{base_slug}_")))
                && !used_folder_dirs_lower.contains(&existing_dir.to_lowercase())
            {
                existing_dir.to_string()
            } else if !used_folder_dirs_lower.contains(&base_slug.to_lowercase()) {
                base_slug
            } else {
                let tok = short_id_token(&fid);
                let mut candidate = if !tok.is_empty() {
                    format!("{base_slug}_{tok}")
                } else {
                    format!("{base_slug}_{folder_counter}")
                };
                let mut n = 2usize;
                while used_folder_dirs_lower.contains(&candidate.to_lowercase()) {
                    candidate = format!("{base_slug}_{n}");
                    n += 1;
                }
                candidate
            };
            used_folder_dirs_lower.insert(dir_name.to_lowercase());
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
        );
        let rel_under_lore = match &sub_dir {
            Some(d) => format!("{d}/{fname}"),
            None => fname,
        };
        let full_rel = format!("lorebook/{rel_under_lore}");
        item.file_path = full_rel.clone();

        let fm = LoreFrontmatter {
            id: item.id.clone(),
            comment: item.comment.clone(),
            keys: item.keys.clone(),
            secondary_keys: item.secondary_keys.clone(),
            insert_order: item.insert_order,
            always_active: item.always_active,
            selective: item.selective,
            use_regex: item.use_regex,
            mode: item.mode.clone(),
            folder_id: item.folder_id.clone(),
            position: item.position.clone(),
            depth: item.depth,
            probability: item.probability,
            enabled: item.enabled,
            selective_logic: item.selective_logic,
            use_probability: item.use_probability,
            extra: item.extra.clone(),
        };
        let rendered = render_frontmatter(&fm, &item.content)?;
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
        );
        let rel = format!("scripts/regex/{fname}");
        item.file_path = rel.clone();
        let mut clean = item.clone();
        clean.file_path = String::new();
        let yaml = serialize_yaml_safe(&clean)?;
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
        );
        let rel = format!("prompts/{fname}");
        p.file_path = rel.clone();
        let fm = PromptFrontmatter {
            id: p.id.clone(),
            block_type: p.block_type.clone(),
            type2: p.type2.clone(),
            role: p.role.clone(),
            name: p.name.clone(),
            inner_format: p.inner_format.clone(),
            default_text: p.default_text.clone(),
            range_start: p.range_start,
            range_end: p.range_end.clone(),
            cache_role: p.cache_role.clone(),
            extra: p.extra.clone(),
        };
        let rendered = render_frontmatter(&fm, &p.text)?;
        files.insert(rel, rendered.into_bytes());
        order.push(fname);
    }

    let order_yaml = serialize_yaml_safe(&SimpleOrderFile { order })?;
    files.insert("prompts/_order.yaml".into(), order_yaml.into_bytes());
    Ok(())
}

pub fn load_workspace(workspace_dir: &Path) -> Result<WorkspaceDocument> {
    let manifest_path = workspace_dir.join("uifumi.yaml");
    if !manifest_path.exists() {
        return Err(UifumiError::Format(format!(
            "공방 매니페스트(uifumi.yaml)를 찾을 수 없습니다: {}",
            workspace_dir.display()
        )));
    }
    let manifest: WorkspaceManifest = deserialize_yaml_safe(&fs::read_to_string(&manifest_path)?)?;
    let raw = read_raw_sidecar(workspace_dir);
    let kind = manifest.kind.or(raw.kind).unwrap_or(ArtifactKind::Charx);

    let (description, first_message, global_note, creator_notes, example_message) = match kind {
        ArtifactKind::Risup => (
            read_text_opt(&workspace_dir.join("main-prompt.md")),
            read_text_opt(&workspace_dir.join("jailbreak.md")),
            read_text_opt(&workspace_dir.join("global-note.md")),
            String::new(),
            String::new(),
        ),
        _ => (
            read_text_opt(&workspace_dir.join("description.md")),
            read_text_opt(&workspace_dir.join("first-message.md")),
            read_text_opt(&workspace_dir.join("global-note.md")),
            read_text_opt(&workspace_dir.join("creator-notes.md")),
            read_text_opt(&workspace_dir.join("example-message.md")),
        ),
    };

    let variables = read_text_opt(&workspace_dir.join("variables.txt"));
    let toggles = read_text_opt(&workspace_dir.join("toggles.txt"));
    let background_html = read_text_opt(&workspace_dir.join("styles").join("background.html"));

    let greetings = load_greetings_dir(workspace_dir)?;
    let lorebook = load_lorebook_dir(workspace_dir)?;
    let lua_triggers = load_lua_dir(workspace_dir)?;
    let regex_scripts = load_regex_dir(workspace_dir)?;
    let trigger_scripts = load_triggers_file(workspace_dir);
    let prompts = load_prompts_dir(workspace_dir)?;
    let assets = scan_assets(workspace_dir)?;

    Ok(WorkspaceDocument {
        workspace_dir: workspace_dir.to_string_lossy().to_string(),
        kind,
        manifest,
        description,
        first_message,
        global_note,
        creator_notes,
        example_message,
        variables,
        toggles,
        background_html,
        greetings,
        lorebook,
        lua_triggers,
        regex_scripts,
        trigger_scripts,
        prompts,
        assets,
    })
}

fn load_greetings_dir(workspace_dir: &Path) -> Result<Vec<GreetingItem>> {
    let dir = workspace_dir.join("greetings");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let order: GreetingOrderFile = fs::read_to_string(dir.join("_order.yaml"))
        .ok()
        .and_then(|s| deserialize_yaml_safe(&s).ok())
        .unwrap_or_default();

    let mut files: Vec<String> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("md"))
        .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()))
        .collect();
    files.sort();
    let existing: HashSet<String> = files.iter().cloned().collect();

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for rec in order.items {
        if existing.contains(&rec.file) && seen.insert(rec.file.clone()) {
            let p = dir.join(&rec.file);
            out.push(GreetingItem {
                id: if rec.id.is_empty() {
                    format!("g_{:03}", out.len() + 1)
                } else {
                    rec.id
                },
                file_path: format!("greetings/{}", rec.file),
                title: if rec.title.is_empty() {
                    format!("대체 인사말 {}", out.len() + 1)
                } else {
                    rec.title
                },
                content: read_text_opt(&p),
            });
        }
    }

    for name in files {
        if seen.insert(name.clone()) {
            let p = dir.join(&name);
            let stem = Path::new(&name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("greeting");
            out.push(GreetingItem {
                id: format!("g_{:03}", out.len() + 1),
                file_path: format!("greetings/{name}"),
                title: if is_legacy_numbered_stem(stem) {
                    format!("대체 인사말 {}", out.len() + 1)
                } else {
                    stem.to_string()
                },
                content: read_text_opt(&p),
            });
        }
    }
    Ok(out)
}

fn collect_md_recursive(root: &Path, current: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(current)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect_md_recursive(root, &path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("md") {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(normalize_zip_path(&rel.to_string_lossy()));
            }
        }
    }
    Ok(())
}

fn load_lorebook_dir(workspace_dir: &Path) -> Result<Vec<LorebookItem>> {
    let dir = workspace_dir.join("lorebook");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let order_path = dir.join("_order.yaml");
    let legacy_index_path = dir.join("_index.yaml");
    let index: LoreOrderFile = fs::read_to_string(&order_path)
        .or_else(|_| fs::read_to_string(&legacy_index_path))
        .ok()
        .and_then(|s| deserialize_yaml_safe(&s).ok())
        .unwrap_or_default();

    let mut folder_by_id: HashMap<String, LoreFolderRecord> = HashMap::new();
    let mut folder_by_dir: HashMap<String, String> = HashMap::new();
    for f in index.folders {
        folder_by_dir.insert(f.dir.clone(), f.id.clone());
        folder_by_id.insert(f.id.clone(), f);
    }

    let mut all_md = Vec::new();
    collect_md_recursive(&dir, &dir, &mut all_md)?;
    let existing_md: HashSet<String> = all_md.iter().cloned().collect();

    let mut seen_md: HashSet<String> = HashSet::new();
    let mut seen_folders: HashSet<String> = HashSet::new();
    let mut items = Vec::new();

    let read_entry = |rel: &str, folder_by_dir: &HashMap<String, String>| -> Result<LorebookItem> {
        let full = dir.join(rel);
        let text = fs::read_to_string(&full)?;
        let (fm, body, has_fm): (LoreFrontmatter, String, bool) =
            parse_frontmatter_with_flag(&text)?;
        let inferred_folder = rel
            .split_once('/')
            .and_then(|(d, _)| folder_by_dir.get(d).cloned());
        let stem = Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("entry")
            .to_string();
        Ok(LorebookItem {
            id: if fm.id.is_empty() { stem.clone() } else { fm.id },
            file_path: format!("lorebook/{rel}"),
            comment: if has_fm || !fm.comment.is_empty() {
                fm.comment
            } else {
                stem
            },
            keys: fm.keys,
            secondary_keys: fm.secondary_keys,
            insert_order: fm.insert_order,
            always_active: fm.always_active,
            selective: fm.selective,
            use_regex: fm.use_regex,
            mode: fm.mode,
            folder_id: fm.folder_id.or(inferred_folder),
            position: fm.position,
            depth: fm.depth,
            probability: fm.probability,
            enabled: fm.enabled,
            selective_logic: fm.selective_logic,
            use_probability: fm.use_probability,
            content: body.trim_end_matches('\n').to_string(),
            extra: fm.extra,
        })
    };

    let make_folder_item = |f: &LoreFolderRecord| LorebookItem {
        id: if !f.entry_id.is_empty() {
            f.entry_id.clone()
        } else {
            f.id.clone()
        },
        file_path: format!("lorebook/{}", f.dir),
        comment: f.name.clone(),
        keys: f.id.clone(),
        insert_order: f.insert_order,
        always_active: f.always_active,
        mode: "folder".into(),
        extra: f.extra.clone(),
        ..Default::default()
    };

    for token in &index.order {
        if let Some(fid) = token.strip_prefix("folder:") {
            if let Some(f) = folder_by_id.get(fid) {
                seen_folders.insert(fid.to_string());
                items.push(make_folder_item(f));
            }
        } else if existing_md.contains(token) && seen_md.insert(token.clone()) {
            items.push(read_entry(token, &folder_by_dir)?);
        }
    }

    for (fid, f) in &folder_by_id {
        if !seen_folders.contains(fid) {
            items.push(make_folder_item(f));
        }
    }

    for rel in all_md {
        if seen_md.insert(rel.clone()) {
            items.push(read_entry(&rel, &folder_by_dir)?);
        }
    }

    Ok(items)
}

fn load_lua_dir(workspace_dir: &Path) -> Result<Vec<LuaTriggerItem>> {
    let dir = workspace_dir.join("scripts").join("lua");
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut files: Vec<String> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("lua"))
        .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()))
        .collect();
    files.sort();
    let existing: HashSet<String> = files.iter().cloned().collect();

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    if let Ok(raw_order) = fs::read_to_string(dir.join("_order.yaml")) {
        if let Ok(order) = deserialize_yaml_safe::<LuaOrderFile>(&raw_order) {
            for rec in order.triggers {
                if existing.contains(&rec.file) && seen.insert(rec.file.clone()) {
                    let p = dir.join(&rec.file);
                    out.push(LuaTriggerItem {
                        id: if rec.id.is_empty() {
                            format!("lua_{:03}", out.len() + 1)
                        } else {
                            rec.id
                        },
                        file_path: format!("scripts/lua/{}", rec.file),
                        name: rec.name,
                        event: if rec.event.is_empty() {
                            "start".into()
                        } else {
                            rec.event
                        },
                        trigger_id: rec.trigger_id,
                        low_level_access: rec.low_level_access,
                        conditions: rec.conditions,
                        extra: rec.extra,
                        content: read_text_opt(&p),
                    });
                }
            }
        }
    } else if let Ok(raw_legacy) = fs::read_to_string(dir.join("_index.yaml")) {
        let idx: Vec<(String, String)> = deserialize_yaml_safe(&raw_legacy).unwrap_or_default();
        let name_map: HashMap<String, String> = idx.into_iter().collect();
        for fname in &files {
            if seen.insert(fname.clone()) {
                let p = dir.join(fname);
                let name = name_map.get(fname).cloned().unwrap_or_else(|| {
                    Path::new(fname)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("main")
                        .to_string()
                });
                out.push(LuaTriggerItem {
                    id: format!("lua_{:03}", out.len() + 1),
                    file_path: format!("scripts/lua/{fname}"),
                    name,
                    event: "start".into(),
                    trigger_id: "trig_001".into(),
                    low_level_access: false,
                    conditions: Vec::new(),
                    extra: Map::new(),
                    content: read_text_opt(&p),
                });
            }
        }
    }

    for fname in files {
        if seen.insert(fname.clone()) {
            let p = dir.join(&fname);
            let stem = Path::new(&fname)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("script")
                .to_string();
            let id = format!("lua_{:03}", out.len() + 1);
            out.push(LuaTriggerItem {
                trigger_id: id.clone(),
                id,
                file_path: format!("scripts/lua/{fname}"),
                name: stem,
                event: "start".into(),
                low_level_access: false,
                conditions: Vec::new(),
                extra: Map::new(),
                content: read_text_opt(&p),
            });
        }
    }

    Ok(out)
}

fn load_regex_dir(workspace_dir: &Path) -> Result<Vec<RegexItem>> {
    let dir = workspace_dir.join("scripts").join("regex");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let order: SimpleOrderFile = fs::read_to_string(dir.join("_order.yaml"))
        .ok()
        .and_then(|s| deserialize_yaml_safe(&s).ok())
        .unwrap_or_default();

    let mut files: Vec<String> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension().and_then(|s| s.to_str()),
                    Some("yaml") | Some("yml")
                )
        })
        .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()))
        .filter(|name| name != "_order.yaml" && name != "_index.yaml")
        .collect();
    files.sort();
    let existing: HashSet<String> = files.iter().cloned().collect();

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let load_one = |fname: &str, idx_hint: usize| -> Result<RegexItem> {
        let p = dir.join(fname);
        let raw = fs::read_to_string(&p)?;
        let mut item: RegexItem = deserialize_yaml_safe(&raw)?;
        item.file_path = format!("scripts/regex/{fname}");
        if item.id.is_empty() {
            item.id = format!("rx_{:03}", idx_hint + 1);
        }
        Ok(item)
    };

    for fname in order.order {
        if existing.contains(&fname) && seen.insert(fname.clone()) {
            out.push(load_one(&fname, out.len())?);
        }
    }
    for fname in files {
        if seen.insert(fname.clone()) {
            out.push(load_one(&fname, out.len())?);
        }
    }
    Ok(out)
}

fn load_triggers_file(workspace_dir: &Path) -> Vec<Value> {
    let path = workspace_dir.join("scripts").join("triggers.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok())
        .unwrap_or_default()
}

fn load_prompts_dir(workspace_dir: &Path) -> Result<Vec<PromptBlockItem>> {
    let dir = workspace_dir.join("prompts");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let order: SimpleOrderFile = fs::read_to_string(dir.join("_order.yaml"))
        .ok()
        .and_then(|s| deserialize_yaml_safe(&s).ok())
        .unwrap_or_default();

    let mut files: Vec<String> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("md"))
        .filter_map(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.to_string()))
        .collect();
    files.sort();
    let existing: HashSet<String> = files.iter().cloned().collect();

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    let load_one = |fname: &str, idx_hint: usize| -> Result<PromptBlockItem> {
        let p = dir.join(fname);
        let (fm, body, _): (PromptFrontmatter, String, bool) =
            parse_frontmatter_with_flag(&fs::read_to_string(p)?)?;
        Ok(PromptBlockItem {
            id: if fm.id.is_empty() {
                format!("prompt_{:03}", idx_hint + 1)
            } else {
                fm.id
            },
            file_path: format!("prompts/{fname}"),
            block_type: fm.block_type,
            type2: fm.type2,
            role: fm.role,
            name: fm.name,
            inner_format: fm.inner_format,
            default_text: fm.default_text,
            range_start: fm.range_start,
            range_end: fm.range_end,
            cache_role: fm.cache_role,
            text: body.trim_end_matches('\n').to_string(),
            extra: fm.extra,
        })
    };

    for fname in order.order {
        if existing.contains(&fname) && seen.insert(fname.clone()) {
            out.push(load_one(&fname, out.len())?);
        }
    }
    for fname in files {
        if seen.insert(fname.clone()) {
            out.push(load_one(&fname, out.len())?);
        }
    }
    Ok(out)
}

pub fn scan_assets(workspace_dir: &Path) -> Result<Vec<AssetEntry>> {
    let assets_dir = workspace_dir.join("assets");
    if !assets_dir.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    collect_assets_recursive(workspace_dir, &assets_dir, &mut out)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn collect_assets_recursive(root: &Path, dir: &Path, out: &mut Vec<AssetEntry>) -> Result<()> {
    for entry in fs::read_dir(dir)?.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() {
            collect_assets_recursive(root, &path, out)?;
        } else if path.is_file() {
            let rel = normalize_zip_path(&path.strip_prefix(root).unwrap().to_string_lossy());
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(AssetEntry {
                is_icon: rel.starts_with("assets/icon/"),
                path: rel,
                name,
                ext,
                size_bytes,
            });
        }
    }
    Ok(())
}
