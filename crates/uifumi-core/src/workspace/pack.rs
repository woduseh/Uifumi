use crate::{
    codec_charx::{
        deterministic_module_id, risu_lore_to_ccv3_with_id_hint, sanitize_rel_path, write_charx,
        AssetPayload, CharxAsset,
    },
    codec_risum::build_risum_streaming_to_writer,
    codec_risup::{build_risup, RisupArchive},
    workspace::{
        load::load_workspace_with_raw,
        mappers::{
            lore_item_to_risu_value_with_hints, onboarding_to_value, prompt_block_to_value,
            regex_item_to_value,
        },
        model::{
            ArtifactKind, AssetEntry, PackReport, RawSidecar, WorkspaceDocument, WorkspaceSummary,
        },
        slug::sanitize_slug,
        triggers::rebuild_triggers,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufWriter, Cursor, Seek, SeekFrom, Write},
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

pub(crate) fn output_filename(doc: &WorkspaceDocument) -> String {
    let stem = sanitize_slug(&doc.manifest.name, "output");
    format!("{stem}.{}", doc.kind.extension())
}

pub fn pack_to_bytes(workspace_dir: &Path) -> Result<(String, ArtifactKind, Vec<u8>)> {
    let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
    let bytes = match doc.kind {
        ArtifactKind::Charx => {
            let mut buffer = Cursor::new(Vec::new());
            pack_charx_streaming(workspace_dir, &doc, &raw, &mut buffer)?;
            buffer.into_inner()
        }
        ArtifactKind::Risum => {
            let mut buffer = Vec::new();
            pack_risum_streaming(workspace_dir, &doc, &raw, &mut buffer)?;
            buffer
        }
        ArtifactKind::Risup => pack_risup(&doc, &raw)?,
    };
    Ok((output_filename(&doc), doc.kind, bytes))
}

pub(crate) fn preview_pack(workspace_dir: &Path) -> Result<(WorkspaceSummary, u64)> {
    let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
    let mut size = crate::archive_io::ArchiveSize::default();
    pack_to_writer(workspace_dir, &doc, &raw, &mut size)?;
    Ok((summarize(&doc), size.seek(SeekFrom::End(0))?))
}

// Verification and uploads need a seekable, finished archive. Keep small
// works in memory and release temporary storage when the reader is dropped.
pub(crate) fn pack_to_spool(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
) -> Result<(tempfile::SpooledTempFile, u64)> {
    let mut output = crate::archive_io::archive_spool();
    pack_to_writer(workspace_dir, doc, raw, &mut output)?;
    let size = output.seek(SeekFrom::End(0))?;
    output.rewind()?;
    Ok((output, size))
}

pub(crate) fn pack_to_writer<W: Write + Seek>(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    mut writer: W,
) -> Result<()> {
    match doc.kind {
        ArtifactKind::Charx => {
            let mut buffered = BufWriter::with_capacity(64 * 1024, writer);
            pack_charx_streaming(workspace_dir, doc, raw, &mut buffered)?;
            buffered.flush()?;
        }
        ArtifactKind::Risum => {
            pack_risum_streaming(workspace_dir, doc, raw, writer)?;
        }
        ArtifactKind::Risup => writer.write_all(&pack_risup(doc, raw)?)?,
    }
    Ok(())
}

pub fn pack_from_dir(workspace_dir: &Path, output_file: &Path) -> Result<PackReport> {
    let (doc, raw) = load_workspace_with_raw(workspace_dir)?;
    let parent = output_file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = tempfile::Builder::new()
        .prefix(".uifumi-")
        .suffix(".tmp")
        .tempfile_in(parent)?;
    pack_to_writer(workspace_dir, &doc, &raw, tmp.as_file())?;
    let byte_size = tmp.as_file().metadata()?.len();
    tmp.persist(output_file).map_err(|e| e.error)?;

    Ok(PackReport {
        output_path: output_file.to_string_lossy().to_string(),
        kind: doc.kind,
        byte_size,
        lorebook_count: doc.lorebook.len(),
        regex_count: doc.regex_scripts.len(),
        asset_count: doc.assets.len(),
    })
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

    let lore_risu: Vec<Value> = doc
        .lorebook
        .iter()
        .map(|it| lore_item_to_risu_value_with_hints(it, raw.lore_hints.get(&it.id)))
        .collect();
    let lore_ccv3: Vec<Value> = lore_risu
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let force_str_id = raw
                .lore_hints
                .get(&doc.lorebook[i].id)
                .is_some_and(|h| h.contains("ccv3_id_str"))
                || doc.lorebook[i]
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
        if !doc.scenario.is_empty()
            || raw.present_keys.contains("card.scenario")
            || data.contains_key("scenario")
        {
            data.insert("scenario".into(), Value::String(doc.scenario.clone()));
        }
        if !doc.personality.is_empty()
            || raw.present_keys.contains("card.personality")
            || data.contains_key("personality")
        {
            data.insert("personality".into(), Value::String(doc.personality.clone()));
        }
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
        ensure_object_mut(data, "character_book").insert("entries".into(), Value::Array(lore_ccv3));

        let residual_risuai = data
            .get("extensions")
            .and_then(|v| v.get("risuai"))
            .and_then(|v| v.as_object());
        let has_residual_toggles = residual_risuai
            .and_then(|r| r.get("toggles"))
            .is_some_and(Value::is_string);
        let has_residual_hide = residual_risuai.is_some_and(|r| r.contains_key("hideChatIcon"));
        let has_residual_ns = residual_risuai.is_some_and(|r| r.contains_key("moduleNamespace"));

        let toggles_on_card = raw.present_keys.contains("card.risuai.toggles")
            || has_residual_toggles
            || !raw.present_keys.contains("charx.module.customModuleToggle");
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
        let write_lla = doc.manifest.low_level_access.is_some();
        let write_hide_icon = hide_on_card && doc.manifest.hide_icon.is_some();
        let write_ns = ns_on_card
            && (doc.manifest.module_namespace.is_some()
                || raw.present_keys.contains("card.risuai.empty_moduleNamespace"));
        let write_onboarding = doc.onboarding.is_some();
        let has_risuai_ext = residual_risuai.is_some();

        if write_bg
            || write_vars
            || write_scripts
            || write_toggles
            || write_lla
            || write_hide_icon
            || write_ns
            || write_onboarding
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
            if let Some(v) = doc.manifest.low_level_access {
                risuai.insert("lowLevelAccess".into(), Value::Bool(v));
            } else {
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
            if let Some(ref ob) = doc.onboarding {
                risuai.insert(
                    "onboarding".into(),
                    onboarding_to_value(ob, &raw.present_keys),
                );
            } else if risuai.get("onboarding").is_some_and(Value::is_object) {
                risuai.remove("onboarding");
            }
            risuai.remove("triggerscript");
            risuai.remove("virtualscript");
        }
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
        if raw.present_keys.contains("charx.module.default_name") && !m.contains_key("name") {
            m.insert(
                "name".into(),
                Value::String(format!("{} Module", doc.manifest.name)),
            );
        }
        if raw
            .present_keys
            .contains("charx.module.default_description")
            && !m.contains_key("description")
        {
            m.insert(
                "description".into(),
                Value::String(format!("Module for {}", doc.manifest.name)),
            );
        }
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
        // RisuAI <= v2026.10.295 deadlocks .charx import when embedded module.risum sets
        // lowLevelAccess: true (CharXImporter asset progress overwrites readModule's confirm);
        // RisuAI's own .charx export writes lowLevelAccess only to card.data.extensions.risuai.
        m.remove("lowLevelAccess");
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

impl RawSidecar {
    pub(crate) fn charx_extras(&self) -> impl Iterator<Item = Result<CharxAsset>> + '_ {
        self.extra_entries_b64.iter().map(|(path, data)| {
            Ok(CharxAsset {
                path: path.clone(),
                data: decode_payload(path, data)?,
            })
        })
    }

    pub(crate) fn embedded_assets(&self) -> impl Iterator<Item = Result<Vec<u8>>> + '_ {
        self.charx_risum_assets_b64.iter().enumerate().map(|(i, data)| {
            decode_payload(&format!("module.risum[{i}]"), data)
        })
    }
}

fn decode_payload(name: &str, data: &str) -> Result<Vec<u8>> {
    B64.decode(data).map_err(|e| {
        UifumiError::Format(format!(".uifumi/raw.json의 {name} Base64 디코드 실패: {e}"))
    })
}

fn pack_charx_streaming<W: std::io::Write + std::io::Seek>(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    writer: W,
) -> Result<()> {
    let (card, module_json) = build_charx_doc_values(doc, raw);

    let paths: Vec<_> = doc
        .assets
        .iter()
        .map(|a| workspace_dir.join(&a.path))
        .collect();
    let assets = doc
        .assets
        .iter()
        .zip(&paths)
        .map(|(a, path)| (a.path.as_str(), AssetPayload::File(path)));
    write_charx(
        card,
        Some(&module_json),
        raw.embedded_assets(),
        &raw.x_meta,
        raw.charx_extras(),
        assets,
        writer,
    )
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

    let lore_risu: Vec<Value> = doc
        .lorebook
        .iter()
        .map(|it| lore_item_to_risu_value_with_hints(it, raw.lore_hints.get(&it.id)))
        .collect();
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
    }

    module_json
}

// Both binary export and Uimori bind the nth payload to the nth tuple.
// A filesystem scan is sorted by path, not by the original module order.
pub(crate) fn risum_asset_entries<'a>(
    doc: &'a WorkspaceDocument,
    raw: &RawSidecar,
) -> Result<Vec<(&'a AssetEntry, Value)>> {
    let by_path: HashMap<_, _> = doc.assets.iter().map(|a| (a.path.as_str(), a)).collect();
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(doc.assets.len());
    for rec in &raw.risum_asset_map {
        let path = sanitize_rel_path(&rec.file_path)?;
        if let Some(&asset) = by_path.get(path.as_str()) {
            seen.insert(asset.path.as_str());
            let mut tuple = vec![json!(rec.name), json!(rec.uri), json!(rec.ext)];
            tuple.extend_from_slice(&rec.extra);
            entries.push((asset, Value::Array(tuple)));
        }
    }
    for asset in &doc.assets {
        if !seen.contains(asset.path.as_str()) {
            entries.push((asset, json!([asset.name, "", asset.ext])));
        }
    }
    Ok(entries)
}

pub(crate) fn build_risum_plan(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
) -> Result<(Value, Vec<PathBuf>)> {
    let (asset_tuples, asset_paths) = risum_asset_entries(doc, raw)?
        .into_iter()
        .map(|(asset, tuple)| (tuple, workspace_dir.join(&asset.path)))
        .unzip();
    let mut module_json = build_risum_doc_value(doc, raw);
    let target_mod = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(&mut module_json)
    };
    if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
        m.insert("assets".into(), Value::Array(asset_tuples));
    }

    Ok((module_json, asset_paths))
}

fn pack_risum_streaming<W: Write>(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    writer: W,
) -> Result<u64> {
    let (module_json, asset_paths) = build_risum_plan(workspace_dir, doc, raw)?;
    build_risum_streaming_to_writer(&module_json, &asset_paths, writer)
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

pub(crate) fn pack_risup(doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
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
