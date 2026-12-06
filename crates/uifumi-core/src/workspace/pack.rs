use crate::{
    codec_charx::{
        build_charx_bytes, build_charx_streaming_to_writer, deterministic_module_id,
        risu_lore_to_ccv3_with_id_hint, sanitize_rel_path, CharxArchive, CharxAsset,
    },
    codec_risum::{build_risum, build_risum_streaming_to_writer},
    codec_risup::{build_risup, RisupArchive},
    workspace::{
        load::load_workspace,
        mappers::{lore_item_to_risu_value, prompt_block_to_value, regex_item_to_value},
        materialize::load_raw_sidecar,
        model::{ArtifactKind, PackReport, RawSidecar, WorkspaceDocument, WorkspaceSummary},
        slug::{sanitize_slug, write_atomic},
        triggers::rebuild_triggers,
    },
    Result,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use std::{
    collections::HashSet,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

fn ensure_object_mut<'a>(parent: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let entry = parent
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("coerced to object")
}

fn pack_loaded(workspace_dir: &Path, doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
    match doc.kind {
        ArtifactKind::Charx => pack_charx(workspace_dir, doc, raw),
        ArtifactKind::Risum => pack_risum(workspace_dir, doc, raw),
        ArtifactKind::Risup => pack_risup(doc, raw),
    }
}

pub fn pack_to_bytes(workspace_dir: &Path) -> Result<(String, ArtifactKind, Vec<u8>)> {
    let doc = load_workspace(workspace_dir)?;
    let raw = load_raw_sidecar(workspace_dir)?;
    let bytes = pack_loaded(workspace_dir, &doc, &raw)?;
    let ext = match doc.kind {
        ArtifactKind::Charx => "charx",
        ArtifactKind::Risum => "risum",
        ArtifactKind::Risup => "risup",
    };
    let stem = sanitize_slug(&doc.manifest.name, "output");
    Ok((format!("{stem}.{ext}"), doc.kind, bytes))
}

pub fn pack_from_dir(workspace_dir: &Path, output_file: &Path) -> Result<PackReport> {
    let doc = load_workspace(workspace_dir)?;
    let raw = load_raw_sidecar(workspace_dir)?;

    let parent = output_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let byte_size = match doc.kind {
        ArtifactKind::Charx => {
            let tmp = tempfile::Builder::new()
                .prefix(".uifumi-")
                .suffix(".tmp")
                .tempfile_in(parent)?;
            {
                let mut writer = BufWriter::with_capacity(64 * 1024, tmp.as_file());
                pack_charx_streaming(workspace_dir, &doc, &raw, &mut writer)?;
                writer.flush()?;
            }
            let len = tmp.as_file().metadata()?.len();
            tmp.persist(output_file).map_err(|e| e.error)?;
            len
        }
        ArtifactKind::Risum => {
            let tmp = tempfile::Builder::new()
                .prefix(".uifumi-")
                .suffix(".tmp")
                .tempfile_in(parent)?;
            let len = pack_risum_streaming(workspace_dir, &doc, &raw, tmp.as_file())?;
            tmp.persist(output_file).map_err(|e| e.error)?;
            len
        }
        ArtifactKind::Risup => {
            let bytes = pack_risup(&doc, &raw)?;
            write_atomic(output_file, &bytes)?;
            bytes.len() as u64
        }
    };

    Ok(PackReport {
        output_path: output_file.to_string_lossy().to_string(),
        kind: doc.kind,
        byte_size,
        lorebook_count: doc.lorebook.len(),
        regex_count: doc.regex_scripts.len(),
        asset_count: doc.assets.len(),
    })
}

fn apply_promoted_uimori_extensions(
    container: &mut serde_json::Map<String, Value>,
    prefix: &str,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
) {
    let profiles_key = format!("{prefix}.uimori.illustrationProfiles");
    let guide_key = format!("{prefix}.uimori.translationGuide");

    if let Some(ref profiles) = doc.illustration_profiles {
        let exts = ensure_object_mut(container, "extensions");
        let uimori = ensure_object_mut(exts, "uimori");
        uimori.insert(
            "illustrationProfiles".into(),
            Value::Array(profiles.clone()),
        );
    } else if raw.present_keys.contains(&profiles_key) {
        if let Some(exts) = container.get_mut("extensions").and_then(|v| v.as_object_mut()) {
            if let Some(uimori) = exts.get_mut("uimori").and_then(|v| v.as_object_mut()) {
                uimori.remove("illustrationProfiles");
            }
        }
    }

    if let Some(ref guide) = doc.translation_guide {
        let exts = ensure_object_mut(container, "extensions");
        let uimori = ensure_object_mut(exts, "uimori");
        uimori.insert("translationGuide".into(), guide.clone());
    } else if raw.present_keys.contains(&guide_key) {
        if let Some(exts) = container.get_mut("extensions").and_then(|v| v.as_object_mut()) {
            if let Some(uimori) = exts.get_mut("uimori").and_then(|v| v.as_object_mut()) {
                uimori.remove("translationGuide");
            }
        }
    }

    let remove_extensions = if let Some(exts) =
        container.get_mut("extensions").and_then(|v| v.as_object_mut())
    {
        let remove_uimori = exts
            .get("uimori")
            .and_then(|v| v.as_object())
            .is_some_and(|u| u.is_empty());
        if remove_uimori {
            exts.remove("uimori");
        }
        exts.is_empty()
    } else {
        false
    };
    if remove_extensions {
        container.remove("extensions");
    }
}

pub fn build_charx_doc_values(doc: &WorkspaceDocument, raw: &RawSidecar) -> (Value, Value) {
    let mut card = raw
        .card
        .clone()
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": { "extensions": { "risuai": {} } }
            })
        });

    let lore_risu: Vec<Value> = doc.lorebook.iter().map(lore_item_to_risu_value).collect();
    let lore_ccv3: Vec<Value> = lore_risu
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let force_str_id = doc.lorebook[i]
                .extra
                .get("__uifumi_ccv3_id_str__")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            risu_lore_to_ccv3_with_id_hint(e, i, force_str_id)
        })
        .collect();
    let regex_vals: Vec<Value> = doc.regex_scripts.iter().map(regex_item_to_value).collect();
    let merged_triggers = rebuild_triggers(&doc.lua_triggers, &doc.trigger_scripts);

    if let Some(root) = card.as_object_mut() {
        root.entry("spec")
            .or_insert_with(|| Value::String("chara_card_v3".into()));
        root.entry("spec_version")
            .or_insert_with(|| Value::String("3.0".into()));
        let data = ensure_object_mut(root, "data");

        data.insert("name".into(), Value::String(doc.manifest.name.clone()));
        data.insert("description".into(), Value::String(doc.description.clone()));
        data.insert("first_mes".into(), Value::String(doc.first_message.clone()));
        data.insert(
            "post_history_instructions".into(),
            Value::String(doc.global_note.clone()),
        );
        data.insert(
            "creator_notes".into(),
            Value::String(doc.creator_notes.clone()),
        );
        data.insert(
            "mes_example".into(),
            Value::String(doc.example_message.clone()),
        );
        data.insert(
            "creator".into(),
            Value::String(doc.manifest.creator.clone()),
        );
        let char_ver_val = if raw.present_keys.contains("card.character_version.number") {
            doc.manifest
                .version
                .parse::<i64>()
                .ok()
                .map(|n| Value::Number(n.into()))
                .or_else(|| {
                    doc.manifest
                        .version
                        .parse::<f64>()
                        .ok()
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                })
                .unwrap_or_else(|| Value::String(doc.manifest.version.clone()))
        } else {
            Value::String(doc.manifest.version.clone())
        };
        data.insert("character_version".into(), char_ver_val);
        data.insert(
            "tags".into(),
            Value::Array(
                doc.manifest
                    .tags
                    .iter()
                    .map(|t| Value::String(t.clone()))
                    .collect(),
            ),
        );
        data.insert(
            "alternate_greetings".into(),
            Value::Array(
                doc.greetings
                    .iter()
                    .map(|g| Value::String(g.content.clone()))
                    .collect(),
            ),
        );
        data.insert("character_book".into(), json!({ "entries": lore_ccv3 }));

        let residual_risuai = data
            .get("extensions")
            .and_then(|v| v.get("risuai"))
            .and_then(|v| v.as_object());
        let has_residual_toggles = residual_risuai
            .and_then(|r| r.get("toggles"))
            .is_some_and(Value::is_string);
        let has_residual_lla = residual_risuai.is_some_and(|r| r.contains_key("lowLevelAccess"));
        let has_residual_hide = residual_risuai.is_some_and(|r| r.contains_key("hideChatIcon"));
        let has_residual_ns = residual_risuai.is_some_and(|r| r.contains_key("moduleNamespace"));

        let toggles_on_card = raw.present_keys.contains("card.risuai.toggles")
            || has_residual_toggles
            || !raw.present_keys.contains("charx.module.customModuleToggle");
        let lla_on_card = raw.present_keys.contains("card.risuai.lowLevelAccess")
            || has_residual_lla
            || !raw.present_keys.contains("charx.module.lowLevelAccess");
        let hide_on_card = raw.present_keys.contains("card.risuai.hideChatIcon")
            || has_residual_hide
            || !raw.present_keys.contains("charx.module.hideIcon");
        let ns_on_card = raw.present_keys.contains("card.risuai.moduleNamespace")
            || has_residual_ns
            || !raw.present_keys.contains("charx.module.namespace");

        let write_bg = !doc.background_html.is_empty()
            || raw.present_keys.contains("card.risuai.backgroundHTML");
        let write_vars = !doc.variables.is_empty()
            || raw.present_keys.contains("card.risuai.defaultVariables");
        let write_scripts =
            !regex_vals.is_empty() || raw.present_keys.contains("card.risuai.customScripts");
        let write_toggles = toggles_on_card
            && (!doc.toggles.is_empty()
                || raw.present_keys.contains("card.risuai.toggles")
                || has_residual_toggles);
        let write_lla = lla_on_card && doc.manifest.low_level_access.is_some();
        let write_hide_icon = hide_on_card && doc.manifest.hide_icon.is_some();
        let write_ns = ns_on_card
            && (doc.manifest.module_namespace.is_some()
                || raw.present_keys.contains("card.risuai.empty_moduleNamespace"));
        let has_risuai_ext = residual_risuai.is_some();

        if write_bg
            || write_vars
            || write_scripts
            || write_toggles
            || write_lla
            || write_hide_icon
            || write_ns
            || has_risuai_ext
        {
            let exts = ensure_object_mut(data, "extensions");
            let risuai = ensure_object_mut(exts, "risuai");
            if write_bg {
                risuai.insert(
                    "backgroundHTML".into(),
                    Value::String(doc.background_html.clone()),
                );
            } else {
                risuai.remove("backgroundHTML");
            }
            if write_vars {
                risuai.insert(
                    "defaultVariables".into(),
                    Value::String(doc.variables.clone()),
                );
            } else {
                risuai.remove("defaultVariables");
            }
            if write_scripts {
                risuai.insert("customScripts".into(), Value::Array(regex_vals.clone()));
            } else {
                risuai.remove("customScripts");
            }
            if write_toggles {
                risuai.insert("toggles".into(), Value::String(doc.toggles.clone()));
            } else if toggles_on_card && risuai.get("toggles").is_some_and(Value::is_string) {
                risuai.remove("toggles");
            }
            if write_lla {
                if let Some(v) = doc.manifest.low_level_access {
                    risuai.insert("lowLevelAccess".into(), Value::Bool(v));
                }
            } else if lla_on_card {
                risuai.remove("lowLevelAccess");
            }
            if write_hide_icon {
                if let Some(v) = doc.manifest.hide_icon {
                    risuai.insert("hideChatIcon".into(), Value::Bool(v));
                }
            } else if hide_on_card {
                risuai.remove("hideChatIcon");
            }
            if write_ns {
                if let Some(ref ns) = doc.manifest.module_namespace {
                    risuai.insert("moduleNamespace".into(), Value::String(ns.clone()));
                } else if raw.present_keys.contains("card.risuai.empty_moduleNamespace") {
                    risuai.insert("moduleNamespace".into(), Value::String(String::new()));
                }
            } else if ns_on_card {
                risuai.remove("moduleNamespace");
            }
            risuai.remove("triggerscript");
            risuai.remove("virtualscript");
        }

        apply_promoted_uimori_extensions(data, "card", doc, raw);
    }

    let mut module_json = raw
        .module_json
        .clone()
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "type": "risuModule",
                "module": {
                    "name": format!("{} Module", doc.manifest.name),
                    "description": format!("Module for {}", doc.manifest.name),
                    "id": doc.manifest.module_id.clone().unwrap_or_else(|| deterministic_module_id(&doc.manifest.name)),
                    "trigger": [],
                    "regex": [],
                    "lorebook": [],
                    "assets": []
                }
            })
        });
    let target_mod = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(&mut module_json)
    };
    if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
        if let Some(ref mid) = doc.manifest.module_id {
            m.insert("id".into(), Value::String(mid.clone()));
        } else if raw.present_keys.contains("charx.module.empty_id") {
            m.insert("id".into(), Value::String(String::new()));
        } else if raw.present_keys.contains("charx.has_module")
            && !raw.present_keys.contains("charx.module.id")
        {
            m.remove("id");
        } else {
            m.insert(
                "id".into(),
                Value::String(deterministic_module_id(&doc.manifest.name)),
            );
        }
        if raw.present_keys.contains("charx.module.namespace") {
            if let Some(ref ns) = doc.manifest.module_namespace {
                m.insert("namespace".into(), Value::String(ns.clone()));
            } else if raw.present_keys.contains("charx.module.empty_namespace") {
                m.insert("namespace".into(), Value::String(String::new()));
            } else {
                m.remove("namespace");
            }
        } else {
            m.remove("namespace");
        }
        m.insert("lorebook".into(), Value::Array(lore_risu));
        m.insert("regex".into(), Value::Array(regex_vals));
        m.insert("trigger".into(), Value::Array(merged_triggers));
        if raw.present_keys.contains("charx.module.lowLevelAccess") {
            if let Some(v) = doc.manifest.low_level_access {
                m.insert("lowLevelAccess".into(), Value::Bool(v));
            } else {
                m.remove("lowLevelAccess");
            }
        } else {
            m.remove("lowLevelAccess");
        }
        if raw.present_keys.contains("charx.module.hideIcon") {
            if let Some(v) = doc.manifest.hide_icon {
                m.insert("hideIcon".into(), Value::Bool(v));
            } else {
                m.remove("hideIcon");
            }
        } else {
            m.remove("hideIcon");
        }
        if raw.present_keys.contains("charx.module.customModuleToggle") {
            m.insert(
                "customModuleToggle".into(),
                Value::String(doc.toggles.clone()),
            );
        } else {
            m.remove("customModuleToggle");
        }
    }

    (card, module_json)
}

fn pack_charx_streaming<W: std::io::Write + std::io::Seek>(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    writer: W,
) -> Result<()> {
    let (card, module_json) = build_charx_doc_values(doc, raw);

    let asset_files: Vec<(String, PathBuf)> = doc
        .assets
        .iter()
        .map(|a| {
            let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
            (a.path.clone(), full)
        })
        .collect();

    let extra_entries: Vec<CharxAsset> = raw
        .extra_entries_b64
        .iter()
        .filter_map(|(p, b64)| {
            B64.decode(b64).ok().map(|data| CharxAsset {
                path: p.clone(),
                data,
            })
        })
        .collect();
    let risum_assets: Vec<Vec<u8>> = raw
        .charx_risum_assets_b64
        .iter()
        .filter_map(|b64| B64.decode(b64).ok())
        .collect();

    build_charx_streaming_to_writer(
        &card,
        Some(&module_json),
        &risum_assets,
        &raw.x_meta,
        &extra_entries,
        &asset_files,
        writer,
    )
}

fn pack_charx(workspace_dir: &Path, doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
    let (card, module_json) = build_charx_doc_values(doc, raw);

    let mut charx_assets = Vec::with_capacity(doc.assets.len());
    for a in &doc.assets {
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let bytes = fs::read(&full)?;
        charx_assets.push(CharxAsset {
            path: a.path.clone(),
            data: bytes,
        });
    }

    let extra_entries: Vec<CharxAsset> = raw
        .extra_entries_b64
        .iter()
        .filter_map(|(p, b64)| {
            B64.decode(b64)
                .ok()
                .map(|data| CharxAsset {
                    path: p.clone(),
                    data,
                })
        })
        .collect();
    let risum_assets: Vec<Vec<u8>> = raw
        .charx_risum_assets_b64
        .iter()
        .filter_map(|b64| B64.decode(b64).ok())
        .collect();

    build_charx_bytes(&CharxArchive {
        card,
        module_json: Some(module_json),
        risum_assets,
        assets: charx_assets,
        x_meta: raw.x_meta.clone(),
        extra_entries,
    })
}

pub fn build_risum_doc_value(doc: &WorkspaceDocument, raw: &RawSidecar) -> Value {
    let mut module_json = raw
        .module_json
        .clone()
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "type": "risuModule",
                "module": {
                    "name": doc.manifest.name.clone(),
                    "description": doc.description.clone(),
                    "id": doc.manifest.module_id.clone().unwrap_or_else(|| deterministic_module_id(&doc.manifest.name)),
                    "trigger": [],
                    "regex": [],
                    "lorebook": [],
                    "assets": []
                }
            })
        });

    let lore_risu: Vec<Value> = doc.lorebook.iter().map(lore_item_to_risu_value).collect();
    let regex_vals: Vec<Value> = doc.regex_scripts.iter().map(regex_item_to_value).collect();
    let merged_triggers = rebuild_triggers(&doc.lua_triggers, &doc.trigger_scripts);

    let target_mod = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(&mut module_json)
    };
    if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
        m.insert("name".into(), Value::String(doc.manifest.name.clone()));
        m.insert("description".into(), Value::String(doc.description.clone()));
        if let Some(ref mid) = doc.manifest.module_id {
            m.insert("id".into(), Value::String(mid.clone()));
        }
        m.insert("lorebook".into(), Value::Array(lore_risu));
        m.insert("regex".into(), Value::Array(regex_vals));
        m.insert("trigger".into(), Value::Array(merged_triggers));
        if let Some(v) = doc.manifest.low_level_access {
            m.insert("lowLevelAccess".into(), Value::Bool(v));
        } else {
            m.remove("lowLevelAccess");
        }
        if let Some(v) = doc.manifest.hide_icon {
            m.insert("hideIcon".into(), Value::Bool(v));
        } else {
            m.remove("hideIcon");
        }
        if let Some(ref ns) = doc.manifest.module_namespace {
            m.insert("namespace".into(), Value::String(ns.clone()));
        } else {
            m.remove("namespace");
        }
        if !doc.variables.is_empty() || raw.present_keys.contains("risum.defaultVariables") {
            m.insert(
                "defaultVariables".into(),
                Value::String(doc.variables.clone()),
            );
        } else {
            m.remove("defaultVariables");
        }
        if !doc.toggles.is_empty() || raw.present_keys.contains("risum.customModuleToggle") {
            m.insert(
                "customModuleToggle".into(),
                Value::String(doc.toggles.clone()),
            );
        } else {
            m.remove("customModuleToggle");
        }
        if !doc.background_html.is_empty() || raw.present_keys.contains("risum.backgroundEmbedding")
        {
            m.insert(
                "backgroundEmbedding".into(),
                Value::String(doc.background_html.clone()),
            );
        } else {
            m.remove("backgroundEmbedding");
        }
        apply_promoted_uimori_extensions(m, "risum", doc, raw);
    }

    module_json
}

fn pack_risum_streaming<W: Write>(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    writer: W,
) -> Result<u64> {
    let mut module_json = build_risum_doc_value(doc, raw);

    let mut asset_tuples: Vec<Value> = Vec::new();
    let mut asset_paths: Vec<PathBuf> = Vec::new();

    let mut seen_paths = HashSet::new();
    for rec in &raw.risum_asset_map {
        let safe_rel = sanitize_rel_path(&rec.file_path)?;
        let full = workspace_dir.join(safe_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if full.exists() {
            seen_paths.insert(safe_rel);
            asset_tuples.push(json!([rec.name, rec.uri, rec.ext]));
            asset_paths.push(full);
        }
    }
    for a in &doc.assets {
        if seen_paths.contains(&a.path) {
            continue;
        }
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        asset_tuples.push(json!([a.name, "", a.ext]));
        asset_paths.push(full);
    }

    let target_mod = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(&mut module_json)
    };
    if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
        m.insert("assets".into(), Value::Array(asset_tuples));
    }

    build_risum_streaming_to_writer(&module_json, &asset_paths, writer)
}

fn pack_risum(workspace_dir: &Path, doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
    let mut module_json = build_risum_doc_value(doc, raw);

    let mut asset_tuples: Vec<Value> = Vec::new();
    let mut asset_buffers: Vec<Vec<u8>> = Vec::new();

    let mut seen_paths = HashSet::new();
    for rec in &raw.risum_asset_map {
        let safe_rel = sanitize_rel_path(&rec.file_path)?;
        let full = workspace_dir.join(safe_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if full.exists() {
            let bytes = fs::read(&full)?;
            seen_paths.insert(safe_rel);
            asset_tuples.push(json!([rec.name, rec.uri, rec.ext]));
            asset_buffers.push(bytes);
        }
    }
    for a in &doc.assets {
        if seen_paths.contains(&a.path) {
            continue;
        }
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let bytes = fs::read(&full)?;
        asset_tuples.push(json!([a.name, "", a.ext]));
        asset_buffers.push(bytes);
    }

    let target_mod = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(&mut module_json)
    };
    if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
        m.insert("assets".into(), Value::Array(asset_tuples));
    }

    build_risum(&module_json, &asset_buffers)
}

pub fn build_risup_doc_value(doc: &WorkspaceDocument, raw: &RawSidecar) -> Value {
    let mut preset = raw
        .preset
        .clone()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = preset.as_object_mut() {
        obj.insert("name".into(), Value::String(doc.manifest.name.clone()));

        if !doc.description.is_empty() || raw.present_keys.contains("risup.mainPrompt") {
            obj.insert("mainPrompt".into(), Value::String(doc.description.clone()));
        } else {
            obj.remove("mainPrompt");
        }
        if !doc.first_message.is_empty() || raw.present_keys.contains("risup.jailbreak") {
            obj.insert("jailbreak".into(), Value::String(doc.first_message.clone()));
        } else {
            obj.remove("jailbreak");
        }
        if !doc.global_note.is_empty() || raw.present_keys.contains("risup.globalNote") {
            obj.insert("globalNote".into(), Value::String(doc.global_note.clone()));
        } else {
            obj.remove("globalNote");
        }

        if let Some(v) = doc.manifest.temperature {
            obj.insert("temperature".into(), json!(v));
        } else {
            obj.remove("temperature");
        }
        if let Some(v) = doc.manifest.max_context {
            obj.insert("maxContext".into(), json!(v));
        } else {
            obj.remove("maxContext");
        }
        if let Some(v) = doc.manifest.max_response {
            obj.insert("maxResponse".into(), json!(v));
        } else {
            obj.remove("maxResponse");
        }
        if let Some(v) = doc.manifest.frequency_penalty {
            obj.insert("frequencyPenalty".into(), json!(v));
        } else {
            obj.remove("frequencyPenalty");
        }
        if let Some(v) = doc.manifest.presence_penalty {
            obj.insert("PresensePenalty".into(), json!(v));
        } else {
            obj.remove("PresensePenalty");
        }
        if let Some(ref v) = doc.manifest.ai_model {
            obj.insert("aiModel".into(), Value::String(v.clone()));
        } else if raw.present_keys.contains("risup.aiModel") {
            obj.insert("aiModel".into(), Value::String(String::new()));
        } else {
            obj.remove("aiModel");
        }

        if !doc.manifest.formatting_order.is_empty()
            || raw.present_keys.contains("risup.formatingOrder")
        {
            obj.insert(
                "formatingOrder".into(),
                Value::Array(doc.manifest.formatting_order.clone()),
            );
        } else {
            obj.remove("formatingOrder");
        }

        if !doc.toggles.is_empty() || raw.present_keys.contains("risup.customPromptTemplateToggle")
        {
            obj.insert(
                "customPromptTemplateToggle".into(),
                Value::String(doc.toggles.clone()),
            );
        } else {
            obj.remove("customPromptTemplateToggle");
        }

        if !doc.variables.is_empty() || raw.present_keys.contains("risup.templateDefaultVariables")
        {
            obj.insert(
                "templateDefaultVariables".into(),
                Value::String(doc.variables.clone()),
            );
        } else {
            obj.remove("templateDefaultVariables");
        }

        if !doc.prompts.is_empty() || raw.present_keys.contains("risup.promptTemplate") {
            let prompt_arr =
                Value::Array(doc.prompts.iter().map(prompt_block_to_value).collect());
            if raw.risup_prompt_template_stringified {
                obj.insert(
                    "promptTemplate".into(),
                    Value::String(
                        serde_json::to_string(&prompt_arr).unwrap_or_else(|_| "[]".into()),
                    ),
                );
            } else {
                obj.insert("promptTemplate".into(), prompt_arr);
            }
        } else {
            obj.remove("promptTemplate");
        }

        if !doc.regex_scripts.is_empty() || raw.present_keys.contains("risup.regex") {
            obj.insert(
                "regex".into(),
                Value::Array(doc.regex_scripts.iter().map(regex_item_to_value).collect()),
            );
        } else {
            obj.remove("regex");
        }
    }
    preset
}

fn pack_risup(doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
    let preset = build_risup_doc_value(doc, raw);
    build_risup(&RisupArchive {
        preset,
        envelope_extras: raw.risup_envelope.clone(),
        compression_mode: raw.risup_compression,
    })
}

pub fn summarize(doc: &WorkspaceDocument) -> WorkspaceSummary {
    WorkspaceSummary {
        workspace_dir: doc.workspace_dir.clone(),
        kind: doc.kind,
        name: doc.manifest.name.clone(),
        lorebook_count: doc.lorebook.len(),
        greeting_count: doc.greetings.len(),
        regex_count: doc.regex_scripts.len(),
        prompt_count: doc.prompts.len(),
        asset_count: doc.assets.len(),
    }
}
