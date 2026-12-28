use crate::{
    codec_charx::{normalize_zip_path, reject_chat_export},
    frontmatter::{deserialize_yaml_safe, normalize_lf, parse_frontmatter_with_flag},
    workspace::{
        mappers::parse_risu_onboarding,
        materialize::load_raw_sidecar,
        model::{
            default_onboarding_mode, ArtifactKind, AssetEntry, CharacterOnboarding, GreetingItem,
            GreetingOrderFile, LoreFolderRecord, LoreFrontmatter, LoreOrderFile, LorebookItem,
            LuaOrderFile, LuaTriggerItem, ManifestFile, OnboardingConfigFile, PromptBlockItem,
            PromptFrontmatter, RawSidecar, RegexFile, RegexItem, SimpleOrderFile,
            WorkspaceDocument, WorkspaceManifest, WORKSPACE_FORMAT_VERSION,
        },
        slug::is_legacy_numbered_stem,
    },
    Result, UifumiError,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::ErrorKind,
    path::Path,
};

fn with_file_context(err: UifumiError, rel_path: &str) -> UifumiError {
    match err {
        UifumiError::Yaml(msg) => UifumiError::Yaml(format!("{rel_path}: {msg}")),
        UifumiError::Format(msg) => UifumiError::Format(format!("{rel_path}: {msg}")),
        UifumiError::Json(e) => UifumiError::Format(format!("{rel_path}: JSON 처리 오류: {e}")),
        other => other,
    }
}

fn read_text_opt(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(s) => Ok(normalize_lf(&s)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(err.into()),
    }
}

fn read_optional_yaml<T: DeserializeOwned + Default>(path: &Path, rel_path: &str) -> Result<T> {
    match fs::read_to_string(path) {
        Ok(raw) if raw.trim().is_empty() => Ok(T::default()),
        Ok(raw) => deserialize_yaml_safe(&raw).map_err(|e| with_file_context(e, rel_path)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(err.into()),
    }
}

pub fn load_workspace(workspace_dir: &Path) -> Result<WorkspaceDocument> {
    load_workspace_with_raw(workspace_dir).map(|(doc, _)| doc)
}

pub(crate) fn load_workspace_with_raw(
    workspace_dir: &Path,
) -> Result<(WorkspaceDocument, RawSidecar)> {
    let manifest_path = workspace_dir.join("uifumi.yaml");
    if !manifest_path.exists() {
        return Err(UifumiError::Format(format!(
            "공방 매니페스트(uifumi.yaml)를 찾을 수 없습니다: {}",
            workspace_dir.display()
        )));
    }
    let manifest_raw = fs::read_to_string(&manifest_path)?;
    let manifest: WorkspaceManifest = if manifest_raw.trim().is_empty() {
        WorkspaceManifest::default()
    } else {
        deserialize_yaml_safe::<ManifestFile>(&manifest_raw)
            .map_err(|e| with_file_context(e, "uifumi.yaml"))?
            .into()
    };
    let raw = load_raw_sidecar(workspace_dir)?;
    let kind = manifest.kind.or(raw.kind).unwrap_or(ArtifactKind::Charx);
    if let (ArtifactKind::Charx, Some(card)) = (kind, &raw.card) {
        reject_chat_export(card).map_err(|e| with_file_context(e, ".uifumi/raw.json"))?;
    }
    let is_legacy_v1 = manifest
        .format_version
        .is_some_and(|v| v < WORKSPACE_FORMAT_VERSION);

    let (description, first_message, global_note, creator_notes, example_message) = match kind {
        ArtifactKind::Risup => (
            read_text_opt(&workspace_dir.join("main-prompt.md"))?,
            read_text_opt(&workspace_dir.join("jailbreak.md"))?,
            read_text_opt(&workspace_dir.join("global-note.md"))?,
            String::new(),
            String::new(),
        ),
        _ => (
            read_text_opt(&workspace_dir.join("description.md"))?,
            read_text_opt(&workspace_dir.join("first-message.md"))?,
            read_text_opt(&workspace_dir.join("global-note.md"))?,
            read_text_opt(&workspace_dir.join("creator-notes.md"))?,
            read_text_opt(&workspace_dir.join("example-message.md"))?,
        ),
    };

    let variables = read_text_opt(&workspace_dir.join("variables.txt"))?;
    let toggles = read_text_opt(&workspace_dir.join("toggles.txt"))?;
    let background_html = read_text_opt(&workspace_dir.join("styles").join("background.html"))?;

    let greetings = load_greetings_dir(workspace_dir, is_legacy_v1)?;
    let lorebook = load_lorebook_dir(workspace_dir)?;
    let lua_triggers = load_lua_dir(workspace_dir)?;
    let regex_scripts = load_regex_dir(workspace_dir)?;
    let trigger_scripts = load_triggers_file(workspace_dir)?;
    let prompts = load_prompts_dir(workspace_dir)?;
    let card = raw.card.as_ref().and_then(|c| c.get("data"));
    let assets = scan_assets_with_card(workspace_dir, card)?;
    let scenario = if kind == ArtifactKind::Charx {
        let p = workspace_dir.join("scenario.md");
        if p.is_file() {
            read_text_opt(&p)?
        } else {
            card.and_then(|c| c.get("scenario"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into()
        }
    } else {
        String::new()
    };
    let personality = if kind == ArtifactKind::Charx {
        let p = workspace_dir.join("personality.md");
        if p.is_file() {
            read_text_opt(&p)?
        } else {
            card.and_then(|c| c.get("personality"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .into()
        }
    } else {
        String::new()
    };
    let onboarding = if kind == ArtifactKind::Charx {
        match load_onboarding_dir(workspace_dir)? {
            Some(ob) => Some(ob),
            None if !raw.present_keys.contains("card.risuai.onboarding") => card
                .and_then(|c| c.pointer("/extensions/risuai/onboarding"))
                .and_then(parse_risu_onboarding),
            None => None,
        }
    } else {
        None
    };

    let doc = WorkspaceDocument {
        workspace_dir: workspace_dir.to_string_lossy().to_string(),
        kind,
        manifest,
        scenario,
        personality,
        description,
        first_message,
        global_note,
        creator_notes,
        example_message,
        variables,
        toggles,
        background_html,
        onboarding,
        greetings,
        lorebook,
        lua_triggers,
        regex_scripts,
        trigger_scripts,
        prompts,
        assets,
    };
    Ok((doc, raw))
}

pub fn reload_workspace_paths(
    workspace_dir: &Path,
    current: &WorkspaceDocument,
    changed_paths: &[String],
) -> Result<WorkspaceDocument> {
    if changed_paths.is_empty() {
        return load_workspace(workspace_dir);
    }

    let mut next = current.clone();
    let is_legacy_v1 = next
        .manifest
        .format_version
        .is_some_and(|v| v < WORKSPACE_FORMAT_VERSION);

    let mut reload_greetings_all = false;
    let mut reload_lorebook_all = false;
    let mut reload_lua_all = false;
    let mut reload_regex_all = false;
    let mut reload_prompts_all = false;
    let mut reload_assets = false;
    let mut reload_ob_config = false;
    let mut reload_ob_html = false;
    let mut reload_ob_fab = false;

    let mut single_greetings: Vec<String> = Vec::new();
    let mut single_lorebook: Vec<String> = Vec::new();
    let mut single_lua: Vec<String> = Vec::new();
    let mut single_regex: Vec<String> = Vec::new();
    let mut single_prompts: Vec<String> = Vec::new();

    for raw in changed_paths {
        let rel = normalize_zip_path(raw);
        let rel = rel.trim_start_matches("./");
        if rel.is_empty() || rel.starts_with(".uifumi/") || rel == ".uifumi" {
            continue;
        }
        match rel {
            "uifumi.yaml" => {
                let manifest_path = workspace_dir.join("uifumi.yaml");
                if !manifest_path.is_file() {
                    return load_workspace(workspace_dir);
                }
                let manifest_raw = fs::read_to_string(&manifest_path)?;
                let manifest: WorkspaceManifest = if manifest_raw.trim().is_empty() {
                    WorkspaceManifest::default()
                } else {
                    deserialize_yaml_safe::<ManifestFile>(&manifest_raw)
                        .map_err(|e| with_file_context(e, "uifumi.yaml"))?
                        .into()
                };
                if manifest.kind.is_some_and(|k| k != next.kind)
                    || manifest.format_version != next.manifest.format_version
                {
                    return load_workspace(workspace_dir);
                }
                next.manifest = manifest;
            }
            "description.md" if next.kind != ArtifactKind::Risup => {
                next.description = read_text_opt(&workspace_dir.join("description.md"))?;
            }
            "main-prompt.md" if next.kind == ArtifactKind::Risup => {
                next.description = read_text_opt(&workspace_dir.join("main-prompt.md"))?;
            }
            "first-message.md" if next.kind != ArtifactKind::Risup => {
                next.first_message = read_text_opt(&workspace_dir.join("first-message.md"))?;
            }
            "jailbreak.md" if next.kind == ArtifactKind::Risup => {
                next.first_message = read_text_opt(&workspace_dir.join("jailbreak.md"))?;
            }
            "global-note.md" => {
                next.global_note = read_text_opt(&workspace_dir.join("global-note.md"))?;
            }
            "creator-notes.md" if next.kind != ArtifactKind::Risup => {
                next.creator_notes = read_text_opt(&workspace_dir.join("creator-notes.md"))?;
            }
            "example-message.md" if next.kind != ArtifactKind::Risup => {
                next.example_message = read_text_opt(&workspace_dir.join("example-message.md"))?;
            }
            "variables.txt" => {
                next.variables = read_text_opt(&workspace_dir.join("variables.txt"))?;
            }
            "toggles.txt" => {
                next.toggles = read_text_opt(&workspace_dir.join("toggles.txt"))?;
            }
            "styles/background.html" => {
                next.background_html =
                    read_text_opt(&workspace_dir.join("styles").join("background.html"))?;
            }
            "scenario.md" if next.kind == ArtifactKind::Charx => {
                next.scenario = read_text_opt(&workspace_dir.join("scenario.md"))?;
            }
            "personality.md" if next.kind == ArtifactKind::Charx => {
                next.personality = read_text_opt(&workspace_dir.join("personality.md"))?;
            }
            "onboarding/config.yaml" if next.kind == ArtifactKind::Charx => {
                reload_ob_config = true;
            }
            "onboarding/index.html" if next.kind == ArtifactKind::Charx => {
                reload_ob_html = true;
            }
            "onboarding/floating-button.html" if next.kind == ArtifactKind::Charx => {
                reload_ob_fab = true;
            }
            "scripts/triggers.json" => {
                next.trigger_scripts = load_triggers_file(workspace_dir)?;
            }
            p if p.starts_with("assets/") || p == "assets" => {
                reload_assets = true;
            }
            p if p.starts_with("greetings/") => {
                if p.ends_with("/_order.yaml") || p.ends_with("/_index.yaml") || !p.ends_with(".md")
                {
                    reload_greetings_all = true;
                } else {
                    single_greetings.push(p.to_string());
                }
            }
            p if p.starts_with("lorebook/") => {
                if p.ends_with("/_order.yaml") || p.ends_with("/_index.yaml") || !p.ends_with(".md")
                {
                    reload_lorebook_all = true;
                } else {
                    single_lorebook.push(p.to_string());
                }
            }
            p if p.starts_with("scripts/lua/") => {
                if p.ends_with("/_order.yaml")
                    || p.ends_with("/_index.yaml")
                    || !p.ends_with(".lua")
                {
                    reload_lua_all = true;
                } else {
                    single_lua.push(p.to_string());
                }
            }
            p if p.starts_with("scripts/regex/") => {
                if p.ends_with("/_order.yaml")
                    || p.ends_with("/_index.yaml")
                    || !(p.ends_with(".yaml") || p.ends_with(".yml"))
                {
                    reload_regex_all = true;
                } else {
                    single_regex.push(p.to_string());
                }
            }
            p if p.starts_with("prompts/") => {
                if p.ends_with("/_order.yaml") || p.ends_with("/_index.yaml") || !p.ends_with(".md")
                {
                    reload_prompts_all = true;
                } else {
                    single_prompts.push(p.to_string());
                }
            }
            _ => {}
        }
    }

    if !reload_greetings_all {
        for rel in &single_greetings {
            let full = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(item) = next.greetings.iter_mut().find(|g| g.file_path == *rel) {
                if full.is_file() {
                    item.content = read_text_opt(&full)?;
                } else {
                    reload_greetings_all = true;
                    break;
                }
            } else {
                reload_greetings_all = true;
                break;
            }
        }
    }
    if reload_greetings_all {
        next.greetings = load_greetings_dir(workspace_dir, is_legacy_v1)?;
    }

    if !reload_lorebook_all {
        let mut folder_by_dir: HashMap<String, String> = HashMap::new();
        for item in &next.lorebook {
            if item.mode == "folder" {
                if let Some(sub) = item.file_path.strip_prefix("lorebook/") {
                    folder_by_dir.insert(sub.to_string(), item.keys.clone());
                }
            }
        }
        for rel in &single_lorebook {
            let full = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(slot) = next
                .lorebook
                .iter_mut()
                .find(|l| l.mode != "folder" && l.file_path == *rel)
            {
                if full.is_file() {
                    let text = fs::read_to_string(&full)?;
                    let (fm, body, has_fm): (LoreFrontmatter, String, bool) =
                        parse_frontmatter_with_flag(&text)
                            .map_err(|e| with_file_context(e, rel))?;
                    let sub_rel = rel.strip_prefix("lorebook/").unwrap_or(rel);
                    let inferred_folder = sub_rel
                        .split_once('/')
                        .and_then(|(d, _)| folder_by_dir.get(d).cloned());
                    let stem = Path::new(sub_rel)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("entry")
                        .to_string();
                    *slot = fm.into_item(rel.clone(), stem, inferred_folder, has_fm, body);
                } else {
                    reload_lorebook_all = true;
                    break;
                }
            } else {
                reload_lorebook_all = true;
                break;
            }
        }
    }
    if reload_lorebook_all {
        next.lorebook = load_lorebook_dir(workspace_dir)?;
    }

    if !reload_lua_all {
        for rel in &single_lua {
            let full = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(item) = next.lua_triggers.iter_mut().find(|l| l.file_path == *rel) {
                if full.is_file() {
                    item.content = read_text_opt(&full)?;
                } else {
                    reload_lua_all = true;
                    break;
                }
            } else {
                reload_lua_all = true;
                break;
            }
        }
    }
    if reload_lua_all {
        next.lua_triggers = load_lua_dir(workspace_dir)?;
    }

    if !reload_regex_all {
        for rel in &single_regex {
            let full = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some((idx, slot)) = next
                .regex_scripts
                .iter_mut()
                .enumerate()
                .find(|(_, r)| r.file_path == *rel)
            {
                if full.is_file() {
                    let raw = fs::read_to_string(&full)?;
                    let file: RegexFile = if raw.trim().is_empty() {
                        RegexFile {
                            regex_type: crate::workspace::model::default_regex_type(),
                            ..Default::default()
                        }
                    } else {
                        deserialize_yaml_safe(&raw).map_err(|e| with_file_context(e, rel))?
                    };
                    *slot = file.into_item(rel.clone(), idx);
                } else {
                    reload_regex_all = true;
                    break;
                }
            } else {
                reload_regex_all = true;
                break;
            }
        }
    }
    if reload_regex_all {
        next.regex_scripts = load_regex_dir(workspace_dir)?;
    }

    if !reload_prompts_all {
        for rel in &single_prompts {
            let full = workspace_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some((idx, slot)) = next
                .prompts
                .iter_mut()
                .enumerate()
                .find(|(_, p)| p.file_path == *rel)
            {
                if full.is_file() {
                    let raw = fs::read_to_string(&full)?;
                    let (fm, body, _): (PromptFrontmatter, String, bool) =
                        parse_frontmatter_with_flag(&raw)
                            .map_err(|e| with_file_context(e, rel))?;
                    *slot = fm.into_item(rel.clone(), idx, body);
                } else {
                    reload_prompts_all = true;
                    break;
                }
            } else {
                reload_prompts_all = true;
                break;
            }
        }
    }
    if reload_prompts_all {
        next.prompts = load_prompts_dir(workspace_dir)?;
    }

    if reload_assets {
        next.assets = scan_assets(workspace_dir)?;
    }

    if reload_ob_config || reload_ob_html || reload_ob_fab {
        let ob_dir = workspace_dir.join("onboarding");
        let cfg_path = ob_dir.join("config.yaml");
        let html_path = ob_dir.join("index.html");
        let fab_path = ob_dir.join("floating-button.html");

        if reload_ob_config {
            let next_html = if reload_ob_html {
                read_text_opt(&html_path)?
            } else {
                next.onboarding
                    .as_ref()
                    .map(|o| o.html.clone())
                    .unwrap_or_default()
            };
            let next_fab = if reload_ob_fab {
                read_text_opt(&fab_path)?
            } else {
                next.onboarding
                    .as_ref()
                    .map(|o| o.floating_button_html.clone())
                    .unwrap_or_default()
            };
            if cfg_path.is_file() {
                let mut cfg: OnboardingConfigFile =
                    read_optional_yaml(&cfg_path, "onboarding/config.yaml")?;
                if cfg.mode.is_empty() {
                    cfg.mode = default_onboarding_mode();
                }
                next.onboarding = Some(cfg.into_onboarding(next_html, next_fab));
            } else if next_html.is_empty() && next_fab.is_empty() {
                next.onboarding = None;
            } else {
                next.onboarding = Some(CharacterOnboarding {
                    mode: if !next_html.is_empty() {
                        "html".into()
                    } else {
                        default_onboarding_mode()
                    },
                    html: next_html,
                    floating_button: !next_fab.is_empty(),
                    floating_button_html: next_fab,
                    ..Default::default()
                });
            }
        } else {
            let html_opt = if reload_ob_html {
                Some(read_text_opt(&html_path)?)
            } else {
                None
            };
            let fab_opt = if reload_ob_fab {
                Some(read_text_opt(&fab_path)?)
            } else {
                None
            };
            if let Some(ref mut ob) = next.onboarding {
                if let Some(h) = html_opt {
                    ob.html = h;
                }
                if let Some(f) = fab_opt {
                    ob.floating_button_html = f;
                }
                if !cfg_path.is_file()
                    && ob.html.is_empty()
                    && ob.floating_button_html.is_empty()
                {
                    next.onboarding = None;
                }
            } else if html_path.is_file() || fab_path.is_file() {
                next.onboarding = load_onboarding_dir(workspace_dir)?;
            }
        }
    }

    Ok(next)
}

fn load_onboarding_dir(workspace_dir: &Path) -> Result<Option<CharacterOnboarding>> {
    let dir = workspace_dir.join("onboarding");
    let cfg_path = dir.join("config.yaml");
    let html_path = dir.join("index.html");
    let fab_path = dir.join("floating-button.html");

    let has_cfg = cfg_path.is_file();
    let has_html = html_path.is_file();
    let has_fab = fab_path.is_file();
    if !has_cfg && !has_html && !has_fab {
        return Ok(None);
    }

    let html = read_text_opt(&html_path)?;
    let fab_html = read_text_opt(&fab_path)?;
    let mut cfg: OnboardingConfigFile = if has_cfg {
        read_optional_yaml(&cfg_path, "onboarding/config.yaml")?
    } else {
        OnboardingConfigFile {
            mode: if !html.is_empty() {
                "html".into()
            } else {
                default_onboarding_mode()
            },
            floating_button: !fab_html.is_empty(),
            ..Default::default()
        }
    };
    if cfg.mode.is_empty() {
        cfg.mode = default_onboarding_mode();
    }
    Ok(Some(cfg.into_onboarding(html, fab_html)))
}

fn load_greetings_dir(workspace_dir: &Path, is_legacy_v1: bool) -> Result<Vec<GreetingItem>> {
    let dir = workspace_dir.join("greetings");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let order: GreetingOrderFile =
        read_optional_yaml(&dir.join("_order.yaml"), "greetings/_order.yaml")?;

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
                content: read_text_opt(&p)?,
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
                title: if is_legacy_v1 && is_legacy_numbered_stem(stem) {
                    format!("대체 인사말 {}", out.len() + 1)
                } else {
                    stem.to_string()
                },
                content: read_text_opt(&p)?,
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
    let index: LoreOrderFile = match fs::read_to_string(&order_path) {
        Ok(raw) if raw.trim().is_empty() => LoreOrderFile::default(),
        Ok(raw) => deserialize_yaml_safe(&raw)
            .map_err(|e| with_file_context(e, "lorebook/_order.yaml"))?,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            read_optional_yaml(&legacy_index_path, "lorebook/_index.yaml")?
        }
        Err(err) => return Err(err.into()),
    };

    let mut folder_by_id: BTreeMap<String, LoreFolderRecord> = BTreeMap::new();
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
        let rel_path = format!("lorebook/{rel}");
        let (fm, body, has_fm): (LoreFrontmatter, String, bool) =
            parse_frontmatter_with_flag(&text).map_err(|e| with_file_context(e, &rel_path))?;
        let inferred_folder = rel
            .split_once('/')
            .and_then(|(d, _)| folder_by_dir.get(d).cloned());
        let stem = Path::new(rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("entry")
            .to_string();
        Ok(fm.into_item(rel_path, stem, inferred_folder, has_fm, body))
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

    match fs::read_to_string(dir.join("_order.yaml")) {
        Ok(raw_order) if raw_order.trim().is_empty() => {}
        Ok(raw_order) => {
            let order: LuaOrderFile = deserialize_yaml_safe(&raw_order)
                .map_err(|e| with_file_context(e, "scripts/lua/_order.yaml"))?;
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
                        content: read_text_opt(&p)?,
                    });
                }
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            match fs::read_to_string(dir.join("_index.yaml")) {
                Ok(raw_legacy) if raw_legacy.trim().is_empty() => {}
                Ok(raw_legacy) => {
                    let idx: Vec<(String, String)> = deserialize_yaml_safe(&raw_legacy)
                        .map_err(|e| with_file_context(e, "scripts/lua/_index.yaml"))?;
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
                                content: read_text_opt(&p)?,
                            });
                        }
                    }
                }
                Err(legacy_err) if legacy_err.kind() == ErrorKind::NotFound => {}
                Err(legacy_err) => return Err(legacy_err.into()),
            }
        }
        Err(err) => return Err(err.into()),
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
                content: read_text_opt(&p)?,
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
    let order: SimpleOrderFile =
        read_optional_yaml(&dir.join("_order.yaml"), "scripts/regex/_order.yaml")?;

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
        let rel_path = format!("scripts/regex/{fname}");
        let file: RegexFile = if raw.trim().is_empty() {
            RegexFile {
                regex_type: crate::workspace::model::default_regex_type(),
                ..Default::default()
            }
        } else {
            deserialize_yaml_safe(&raw).map_err(|e| with_file_context(e, &rel_path))?
        };
        Ok(file.into_item(rel_path, idx_hint))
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

fn load_triggers_file(workspace_dir: &Path) -> Result<Vec<Value>> {
    let path = workspace_dir.join("scripts").join("triggers.json");
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<Vec<Value>>(&raw)
            .map_err(|e| with_file_context(e.into(), "scripts/triggers.json")),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err.into()),
    }
}

fn load_prompts_dir(workspace_dir: &Path) -> Result<Vec<PromptBlockItem>> {
    let dir = workspace_dir.join("prompts");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let order: SimpleOrderFile =
        read_optional_yaml(&dir.join("_order.yaml"), "prompts/_order.yaml")?;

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
        let rel_path = format!("prompts/{fname}");
        let (fm, body, _): (PromptFrontmatter, String, bool) =
            parse_frontmatter_with_flag(&fs::read_to_string(p)?)
                .map_err(|e| with_file_context(e, &rel_path))?;
        Ok(fm.into_item(rel_path, idx_hint, body))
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
    let raw = load_raw_sidecar(workspace_dir)?;
    scan_assets_with_card(workspace_dir, raw.card.as_ref().and_then(|c| c.get("data")))
}

fn scan_assets_with_card(workspace_dir: &Path, card: Option<&Value>) -> Result<Vec<AssetEntry>> {
    let assets_dir = workspace_dir.join("assets");
    if !assets_dir.try_exists()? {
        return Ok(Vec::new());
    }
    let mut out = collect_assets(workspace_dir, &assets_dir)?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    if let Some(bindings) = card.and_then(|c| c.get("assets")).and_then(Value::as_array) {
        for binding in bindings {
            let Some(path) = binding["uri"].as_str().and_then(crate::codec_charx::resolve_local_asset_path) else {
                continue;
            };
            let Some(name) = binding["name"].as_str().filter(|name| !name.is_empty()) else {
                continue;
            };
            if let Ok(index) = out.binary_search_by(|a| a.path.cmp(&path)) {
                let asset = &mut out[index];
                if name != asset.name && !asset.aliases.iter().any(|alias| alias == name) {
                    asset.aliases.push(name.to_owned());
                }
            }
        }
    }
    Ok(out)
}

// The sorted scan also drives the RISUM payload plan. Keep nested files
// without recursing on the stack or following directory symlinks.
fn collect_assets(root: &Path, dir: &Path) -> Result<Vec<AssetEntry>> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let ft = entry.file_type()?;
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                pending.push(path);
            } else if ft.is_file() {
                let Ok(stripped) = path.strip_prefix(root) else {
                    continue;
                };
                let rel = normalize_zip_path(&stripped.to_string_lossy());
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
                let size_bytes = entry.metadata()?.len();
                out.push(AssetEntry {
                    aliases: Vec::new(),
                    is_icon: rel.starts_with("assets/icon/"),
                    path: rel,
                    name,
                    ext,
                    size_bytes,
                });
            }
        }
    }
    Ok(out)
}
