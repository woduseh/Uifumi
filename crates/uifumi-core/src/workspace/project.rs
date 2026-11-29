use crate::{
    codec_charx::{
        build_charx_bytes, ccv3_lore_to_risu, detect_magic_ext, normalize_regex_entry,
        normalize_regex_type, normalize_zip_path, parse_charx_bytes, parse_json_card,
        parse_png_card, risu_lore_to_ccv3, CharxArchive, CharxAsset,
    },
    codec_risum::{build_risum, parse_risum},
    codec_risup::{build_risup, parse_risup, RisupArchive, RisupCompressionMode},
    workspace::{
        fs_store::{load_workspace, read_raw_sidecar, save_workspace, write_raw_sidecar},
        model::{
            ArtifactKind, GreetingItem, LorebookItem, PackReport, PromptBlockItem, RawSidecar,
            RegexItem, RisumAssetRecord, WorkspaceDocument, WorkspaceManifest, WorkspaceSummary,
            RESIDUAL_FORMAT_VERSION, WORKSPACE_FORMAT_VERSION,
        },
        slug::{assign_stable_filename, sanitize_slug, write_atomic},
        triggers::{extract_triggers_to_lua_and_skeleton, rebuild_triggers},
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::Path,
};
use uuid::Uuid;

fn value_as_key_string(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

fn parse_risu_lore_entries(raw_entries: &[Value]) -> Vec<LorebookItem> {
    let known_keys = [
        "id",
        "key",
        "secondkey",
        "comment",
        "name",
        "content",
        "mode",
        "insertorder",
        "alwaysActive",
        "selective",
        "useRegex",
        "folder",
        "position",
        "depth",
        "probability",
        "enabled",
        "selectiveLogic",
        "useProbability",
    ];
    raw_entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mode = e
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("normal")
                .to_string();
            let keys = value_as_key_string(e.get("key"));
            let id = e
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    if mode == "folder" && !keys.is_empty() {
                        Some(keys.clone())
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| format!("lore_{:04}", i + 1));

            let mut extra = Map::new();
            if let Some(obj) = e.as_object() {
                for (k, v) in obj {
                    if !known_keys.contains(&k.as_str()) {
                        extra.insert(k.clone(), v.clone());
                    }
                }
            }
            if matches!(e.get("id"), Some(Value::String(s)) if s.is_empty()) {
                extra.insert("__uifumi_empty_id__".into(), Value::Bool(true));
            }
            if matches!(e.get("insertorder"), Some(Value::Null)) {
                extra.insert("__uifumi_null_insertorder__".into(), Value::Bool(true));
            }

            LorebookItem {
                id,
                file_path: String::new(),
                comment: e
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .or_else(|| e.get("name").and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_string(),
                keys,
                secondary_keys: value_as_key_string(e.get("secondkey")),
                insert_order: e.get("insertorder").and_then(|v| v.as_i64()).unwrap_or(100),
                always_active: e
                    .get("alwaysActive")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                selective: e.get("selective").and_then(|v| v.as_bool()).unwrap_or(false),
                use_regex: e.get("useRegex").and_then(|v| v.as_bool()).unwrap_or(false),
                mode,
                folder_id: e
                    .get("folder")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                position: e
                    .get("position")
                    .and_then(|v| v.as_str())
                    .unwrap_or("before_char")
                    .to_string(),
                depth: e.get("depth").and_then(|v| v.as_i64()).unwrap_or(0),
                probability: e.get("probability").and_then(|v| v.as_i64()).unwrap_or(100),
                enabled: e.get("enabled").and_then(|v| v.as_bool()),
                selective_logic: e.get("selectiveLogic").and_then(|v| v.as_i64()),
                use_probability: e.get("useProbability").and_then(|v| v.as_bool()),
                content: e
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                extra,
            }
        })
        .collect()
}

fn lore_item_to_risu_value(item: &LorebookItem) -> Value {
    let mut map = item.extra.clone();
    let had_empty_id = map.remove("__uifumi_empty_id__").is_some();
    let had_null_insertorder = map.remove("__uifumi_null_insertorder__").is_some();
    let insert_order_val = if had_null_insertorder && item.insert_order == 100 {
        Value::Null
    } else {
        json!(item.insert_order)
    };
    if item.mode == "folder" {
        let key = if !item.keys.is_empty() {
            item.keys.clone()
        } else if item.id.starts_with("folder:") {
            item.id.clone()
        } else {
            format!("folder:{}", item.id)
        };
        if had_empty_id && (item.id.is_empty() || item.id == key || item.id.starts_with("lore_")) {
            map.insert("id".into(), Value::String(String::new()));
        } else if !item.id.is_empty() && item.id != key {
            map.insert("id".into(), Value::String(item.id.clone()));
        }
        map.insert("key".into(), Value::String(key));
        map.insert("secondkey".into(), Value::String(String::new()));
        map.insert("comment".into(), Value::String(item.comment.clone()));
        map.insert("content".into(), Value::String(String::new()));
        map.insert("mode".into(), Value::String("folder".into()));
        map.insert("insertorder".into(), insert_order_val);
        map.insert("alwaysActive".into(), Value::Bool(item.always_active));
        map.insert("selective".into(), Value::Bool(false));
        map.insert("useRegex".into(), Value::Bool(false));
        return Value::Object(map);
    }
    if had_empty_id && item.id.starts_with("lore_") {
        map.insert("id".into(), Value::String(String::new()));
    } else if !item.id.is_empty() {
        map.insert("id".into(), Value::String(item.id.clone()));
    }
    map.insert("key".into(), Value::String(item.keys.clone()));
    map.insert("secondkey".into(), Value::String(item.secondary_keys.clone()));
    map.insert("comment".into(), Value::String(item.comment.clone()));
    map.insert("content".into(), Value::String(item.content.clone()));
    map.insert("mode".into(), Value::String(item.mode.clone()));
    map.insert("insertorder".into(), insert_order_val);
    map.insert("alwaysActive".into(), Value::Bool(item.always_active));
    map.insert("selective".into(), Value::Bool(item.selective));
    map.insert("useRegex".into(), Value::Bool(item.use_regex));
    if !item.position.is_empty() && item.position != "before_char" {
        map.insert("position".into(), Value::String(item.position.clone()));
    }
    if item.depth != 0 {
        map.insert("depth".into(), json!(item.depth));
    }
    if item.probability != 100 {
        map.insert("probability".into(), json!(item.probability));
    }
    if let Some(enabled) = item.enabled {
        map.insert("enabled".into(), Value::Bool(enabled));
    }
    if let Some(sel_logic) = item.selective_logic {
        map.insert("selectiveLogic".into(), json!(sel_logic));
    }
    if let Some(use_prob) = item.use_probability {
        map.insert("useProbability".into(), Value::Bool(use_prob));
    }
    if let Some(ref fid) = item.folder_id {
        if !fid.is_empty() {
            map.insert("folder".into(), Value::String(fid.clone()));
        }
    }
    Value::Object(map)
}

fn parse_regex_entries(raw: &[Value]) -> Vec<RegexItem> {
    let known = [
        "comment", "type", "flag", "ableFlag", "in", "out", "find", "replace",
    ];
    raw.iter()
        .enumerate()
        .map(|(idx, val)| {
            let mut copy = val.clone();
            normalize_regex_entry(&mut copy);
            let mut extra = Map::new();
            if let Some(obj) = copy.as_object() {
                for (k, v) in obj {
                    if !known.contains(&k.as_str()) {
                        extra.insert(k.clone(), v.clone());
                    }
                }
            }
            RegexItem {
                id: format!("rx_{:03}", idx + 1),
                file_path: String::new(),
                comment: copy
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                regex_type: copy
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("editdisplay")
                    .to_string(),
                flag: copy
                    .get("flag")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                able_flag: copy
                    .get("ableFlag")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                in_pattern: copy
                    .get("in")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                out_pattern: copy
                    .get("out")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                extra,
            }
        })
        .collect()
}

fn regex_item_to_value(item: &RegexItem) -> Value {
    let mut map = item.extra.clone();
    map.insert("comment".into(), Value::String(item.comment.clone()));
    map.insert("in".into(), Value::String(item.in_pattern.clone()));
    map.insert("out".into(), Value::String(item.out_pattern.clone()));
    map.insert(
        "type".into(),
        Value::String(normalize_regex_type(&item.regex_type)),
    );
    if !item.flag.is_empty() {
        map.insert("flag".into(), Value::String(item.flag.clone()));
    }
    map.insert("ableFlag".into(), Value::Bool(item.able_flag));
    Value::Object(map)
}

fn parse_prompt_blocks(raw: &[Value]) -> Vec<PromptBlockItem> {
    raw.iter()
        .enumerate()
        .map(|(i, v)| {
            let Some(obj) = v.as_object() else {
                return PromptBlockItem {
                    id: format!("prompt_{:03}", i + 1),
                    block_type: "plain".into(),
                    ..Default::default()
                };
            };
            let known = [
                "type",
                "type2",
                "role",
                "name",
                "text",
                "innerFormat",
                "defaultText",
                "rangeStart",
                "rangeEnd",
                "cacheRole",
            ];
            let mut extra = Map::new();
            for (k, val) in obj {
                if !known.contains(&k.as_str()) {
                    extra.insert(k.clone(), val.clone());
                }
            }
            PromptBlockItem {
                id: format!("prompt_{:03}", i + 1),
                file_path: String::new(),
                block_type: obj
                    .get("type")
                    .and_then(|x| x.as_str())
                    .unwrap_or("plain")
                    .to_string(),
                type2: obj
                    .get("type2")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                role: obj
                    .get("role")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                name: obj
                    .get("name")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                inner_format: obj
                    .get("innerFormat")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                default_text: obj
                    .get("defaultText")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                range_start: obj.get("rangeStart").and_then(|x| x.as_i64()),
                range_end: obj.get("rangeEnd").cloned(),
                cache_role: obj
                    .get("cacheRole")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
                text: obj
                    .get("text")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string(),
                extra,
            }
        })
        .collect()
}

fn prompt_block_to_value(item: &PromptBlockItem) -> Value {
    let mut map = item.extra.clone();
    map.insert("type".into(), Value::String(item.block_type.clone()));
    if let Some(ref v) = item.type2 {
        map.insert("type2".into(), Value::String(v.clone()));
    }
    if let Some(ref v) = item.role {
        map.insert("role".into(), Value::String(v.clone()));
    }
    if let Some(ref v) = item.name {
        map.insert("name".into(), Value::String(v.clone()));
    }
    if let Some(ref v) = item.inner_format {
        map.insert("innerFormat".into(), Value::String(v.clone()));
    }
    if let Some(ref v) = item.default_text {
        map.insert("defaultText".into(), Value::String(v.clone()));
    }
    if let Some(v) = item.range_start {
        map.insert("rangeStart".into(), json!(v));
    }
    if let Some(ref v) = item.range_end {
        map.insert("rangeEnd".into(), v.clone());
    }
    if let Some(ref v) = item.cache_role {
        map.insert("cacheRole".into(), Value::String(v.clone()));
    }
    if matches!(
        item.block_type.as_str(),
        "plain" | "jailbreak" | "cot" | "chatML"
    ) || !item.text.is_empty()
    {
        map.insert("text".into(), Value::String(item.text.clone()));
    }
    Value::Object(map)
}

fn strip_promoted_charx(
    card: &mut Value,
    module_json: &mut Option<Value>,
    present_keys: &mut BTreeSet<String>,
) {
    if let Some(data) = card.get_mut("data").and_then(|v| v.as_object_mut()) {
        for key in [
            "name",
            "description",
            "first_mes",
            "post_history_instructions",
            "creator_notes",
            "mes_example",
            "creator",
            "character_version",
            "tags",
            "alternate_greetings",
            "character_book",
            "assets",
        ] {
            if data.remove(key).is_some() {
                present_keys.insert(format!("card.{key}"));
            }
        }
        if let Some(risu) = data
            .get_mut("extensions")
            .and_then(|v| v.get_mut("risuai"))
            .and_then(|v| v.as_object_mut())
        {
            for key in [
                "backgroundHTML",
                "defaultVariables",
                "customScripts",
                "triggerscript",
                "virtualscript",
            ] {
                if risu.remove(key).is_some() {
                    present_keys.insert(format!("card.risuai.{key}"));
                }
            }
        }
    }

    if let Some(mod_val) = module_json.as_mut() {
        let target = if mod_val.get("module").is_some() {
            mod_val.get_mut("module")
        } else {
            Some(mod_val)
        };
        if let Some(m) = target.and_then(|v| v.as_object_mut()) {
            for key in [
                "lorebook",
                "regex",
                "trigger",
                "lowLevelAccess",
                "hideIcon",
                "customModuleToggle",
            ] {
                if m.remove(key).is_some() {
                    present_keys.insert(format!("charx.module.{key}"));
                }
            }
        }
    }
}

fn strip_promoted_risum(module_json: &mut Value, present_keys: &mut BTreeSet<String>) {
    let target = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(module_json)
    };
    if let Some(m) = target.and_then(|v| v.as_object_mut()) {
        for key in [
            "name",
            "description",
            "id",
            "namespace",
            "lorebook",
            "regex",
            "trigger",
            "lowLevelAccess",
            "hideIcon",
            "defaultVariables",
            "customModuleToggle",
            "backgroundEmbedding",
            "assets",
        ] {
            if m.remove(key).is_some() {
                present_keys.insert(format!("risum.{key}"));
            }
        }
    }
}

fn strip_promoted_risup(preset: &mut Value, present_keys: &mut BTreeSet<String>) {
    if let Some(obj) = preset.as_object_mut() {
        for key in [
            "name",
            "mainPrompt",
            "jailbreak",
            "globalNote",
            "temperature",
            "maxContext",
            "maxResponse",
            "frequencyPenalty",
            "PresensePenalty",
            "aiModel",
            "formatingOrder",
            "customPromptTemplateToggle",
            "templateDefaultVariables",
            "promptTemplate",
            "regex",
        ] {
            if obj.remove(key).is_some() {
                present_keys.insert(format!("risup.{key}"));
            }
        }
    }
}

pub fn init_workspace(
    workspace_dir: &Path,
    kind: ArtifactKind,
    name: &str,
) -> Result<WorkspaceDocument> {
    fs::create_dir_all(workspace_dir)?;
    let display_name = if name.trim().is_empty() {
        "새 작품"
    } else {
        name.trim()
    };

    let manifest = WorkspaceManifest {
        format_version: Some(WORKSPACE_FORMAT_VERSION),
        kind: Some(kind),
        name: display_name.to_string(),
        version: "1.0.0".to_string(),
        creator: String::new(),
        tags: Vec::new(),
        module_id: if kind == ArtifactKind::Risum {
            Some(Uuid::new_v4().to_string())
        } else {
            None
        },
        formatting_order: if kind == ArtifactKind::Risup {
            vec![
                json!("main"),
                json!("description"),
                json!("personaPrompt"),
                json!("lorebook"),
                json!("chats"),
                json!("lastChat"),
                json!("jailbreak"),
                json!("globalNote"),
                json!("authorNote"),
                json!("postEverything"),
            ]
        } else {
            Vec::new()
        },
        ..Default::default()
    };

    let mut prompts = Vec::new();
    if kind == ArtifactKind::Risup {
        prompts.push(PromptBlockItem {
            id: "prompt_001".into(),
            file_path: "prompts/plain_메인_프롬프트.md".into(),
            block_type: "plain".into(),
            type2: Some("main".into()),
            role: Some("system".into()),
            name: Some("메인 프롬프트".into()),
            text: "당신은 이야기의 서술자입니다.".into(),
            ..Default::default()
        });
    }

    let doc = WorkspaceDocument {
        workspace_dir: workspace_dir.to_string_lossy().to_string(),
        kind,
        manifest,
        description: String::new(),
        first_message: if kind == ArtifactKind::Charx {
            "고서관의 낡은 문이 천천히 열립니다.".into()
        } else {
            String::new()
        },
        global_note: String::new(),
        creator_notes: String::new(),
        example_message: String::new(),
        variables: String::new(),
        toggles: String::new(),
        background_html: String::new(),
        greetings: Vec::new(),
        lorebook: Vec::new(),
        lua_triggers: Vec::new(),
        regex_scripts: Vec::new(),
        trigger_scripts: Vec::new(),
        prompts,
        assets: Vec::new(),
    };

    let raw = RawSidecar {
        residual_version: RESIDUAL_FORMAT_VERSION,
        kind: Some(kind),
        ..Default::default()
    };
    write_raw_sidecar(workspace_dir, &raw)?;
    save_workspace(workspace_dir, &doc)?;
    load_workspace(workspace_dir)
}

pub fn unpack_bytes_to_dir(
    ext: &str,
    fallback_name: &str,
    bytes: &[u8],
    target_dir: &Path,
) -> Result<WorkspaceSummary> {
    fs::create_dir_all(target_dir)?;
    let lower_ext = ext.trim_start_matches('.').to_ascii_lowercase();
    match lower_ext.as_str() {
        "charx" | "png" | "json" => {
            let archive = match lower_ext.as_str() {
                "png" => parse_png_card(bytes)?,
                "json" => parse_json_card(bytes)?,
                _ => parse_charx_bytes(bytes)?,
            };
            unpack_charx_archive(archive, target_dir, fallback_name)
        }
        "risum" => {
            let archive = parse_risum(bytes)?;
            unpack_risum_archive(archive.module_json, archive.assets, target_dir, fallback_name)
        }
        "risup" => {
            let archive = parse_risup(bytes)?;
            unpack_risup_archive(archive, target_dir, fallback_name)
        }
        _ => Err(UifumiError::Format(format!(
            "지원하지 않는 파일 형식입니다: .{lower_ext}"
        ))),
    }
}

pub fn unpack_to_dir(source_file: &Path, target_dir: &Path) -> Result<WorkspaceSummary> {
    let bytes = fs::read(source_file)?;
    let ext = source_file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let fallback_name = source_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    unpack_bytes_to_dir(ext, fallback_name, &bytes, target_dir)
}

fn unpack_charx_archive(
    archive: CharxArchive,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<WorkspaceSummary> {
    let data = archive
        .card
        .get("data")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let risu_ext = data
        .get("extensions")
        .and_then(|v| v.get("risuai"))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mod_obj = archive
        .module_json
        .as_ref()
        .and_then(|m| m.get("module").or(Some(m)))
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();

    let name = data
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_string();

    let triggers: Vec<Value> = mod_obj
        .get("trigger")
        .and_then(|v| v.as_array())
        .or_else(|| risu_ext.get("triggerscript").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();
    let (lua_triggers, skeleton_triggers) = extract_triggers_to_lua_and_skeleton(&triggers);

    let lore_raw: Vec<Value> = if let Some(arr) = mod_obj.get("lorebook").and_then(|v| v.as_array())
    {
        arr.clone()
    } else if let Some(arr) = data
        .get("character_book")
        .and_then(|v| v.get("entries"))
        .and_then(|v| v.as_array())
    {
        arr.iter().map(ccv3_lore_to_risu).collect()
    } else {
        Vec::new()
    };

    let regex_raw: Vec<Value> = mod_obj
        .get("regex")
        .and_then(|v| v.as_array())
        .or_else(|| risu_ext.get("customScripts").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();

    let alt_greetings: Vec<GreetingItem> = data
        .get("alternate_greetings")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .enumerate()
                .filter_map(|(i, v)| v.as_str().map(|s| (i, s)))
                .map(|(i, s)| GreetingItem {
                    id: format!("g_{:03}", i + 1),
                    file_path: String::new(),
                    title: format!("대체 인사말 {}", i + 1),
                    content: s.to_string(),
                })
                .collect()
        })
        .unwrap_or_default();

    for asset in &archive.assets {
        let rel = normalize_zip_path(&asset.path);
        let dest = target_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        write_atomic(&dest, &asset.data)?;
    }

    let mut residual_card = archive.card.clone();
    let mut residual_module = archive.module_json.clone();
    let mut present_keys = BTreeSet::new();
    strip_promoted_charx(&mut residual_card, &mut residual_module, &mut present_keys);

    let raw = RawSidecar {
        residual_version: RESIDUAL_FORMAT_VERSION,
        kind: Some(ArtifactKind::Charx),
        card: Some(residual_card),
        module_json: residual_module,
        preset: None,
        present_keys,
        risup_prompt_template_stringified: false,
        risup_envelope: Map::new(),
        risup_compression: RisupCompressionMode::Gzip,
        x_meta: archive.x_meta.clone(),
        extra_entries_b64: archive
            .extra_entries
            .iter()
            .map(|e| (normalize_zip_path(&e.path), B64.encode(&e.data)))
            .collect(),
        risum_asset_map: Vec::new(),
        charx_risum_assets_b64: archive.risum_assets.iter().map(|b| B64.encode(b)).collect(),
    };
    write_raw_sidecar(target_dir, &raw)?;

    let manifest = WorkspaceManifest {
        format_version: Some(WORKSPACE_FORMAT_VERSION),
        kind: Some(ArtifactKind::Charx),
        name: name.clone(),
        version: data
            .get("character_version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        creator: data
            .get("creator")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        tags: data
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        module_id: mod_obj
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
        module_namespace: mod_obj
            .get("namespace")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
        low_level_access: mod_obj.get("lowLevelAccess").and_then(|v| v.as_bool()),
        hide_icon: mod_obj.get("hideIcon").and_then(|v| v.as_bool()),
        ..Default::default()
    };

    let doc = WorkspaceDocument {
        workspace_dir: target_dir.to_string_lossy().to_string(),
        kind: ArtifactKind::Charx,
        manifest,
        description: data
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        first_message: data
            .get("first_mes")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        global_note: data
            .get("post_history_instructions")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        creator_notes: data
            .get("creator_notes")
            .and_then(|v| v.as_str())
            .or_else(|| data.get("creatorcomment").and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string(),
        example_message: data
            .get("mes_example")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        variables: risu_ext
            .get("defaultVariables")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        toggles: mod_obj
            .get("customModuleToggle")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        background_html: risu_ext
            .get("backgroundHTML")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        greetings: alt_greetings,
        lorebook: parse_risu_lore_entries(&lore_raw),
        lua_triggers,
        regex_scripts: parse_regex_entries(&regex_raw),
        trigger_scripts: skeleton_triggers,
        prompts: Vec::new(),
        assets: Vec::new(),
    };

    save_workspace(target_dir, &doc)?;
    let loaded = load_workspace(target_dir)?;
    Ok(summarize(&loaded))
}

fn unpack_risum_archive(
    module_json: Value,
    assets: Vec<Vec<u8>>,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<WorkspaceSummary> {
    let mod_obj = module_json
        .get("module")
        .unwrap_or(&module_json)
        .as_object()
        .cloned()
        .unwrap_or_default();

    let name = mod_obj
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_string();

    let tuples = mod_obj
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut risum_asset_map = Vec::new();
    let mut used_asset_paths = HashSet::new();
    for (idx, bytes) in assets.iter().enumerate() {
        let tuple = tuples.get(idx).and_then(|v| v.as_array());
        let asset_name = tuple
            .and_then(|t| t.first())
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("asset_{:04}", idx));
        let uri = tuple
            .and_then(|t| t.get(1))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let ext = tuple
            .and_then(|t| t.get(2))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
            .unwrap_or_else(|| detect_magic_ext(bytes).to_string());
        let slug = sanitize_slug(&asset_name, &format!("asset_{idx:04}"));
        let fname = assign_stable_filename(
            "",
            "assets",
            &slug,
            &ext,
            &format!("a{idx}"),
            &mut used_asset_paths,
        );
        let rel = format!("assets/{fname}");
        write_atomic(&target_dir.join(&rel), bytes)?;
        risum_asset_map.push(RisumAssetRecord {
            file_path: rel,
            name: asset_name,
            uri,
            ext,
        });
    }

    let mut residual_module = module_json.clone();
    let mut present_keys = BTreeSet::new();
    strip_promoted_risum(&mut residual_module, &mut present_keys);

    let raw = RawSidecar {
        residual_version: RESIDUAL_FORMAT_VERSION,
        kind: Some(ArtifactKind::Risum),
        module_json: Some(residual_module),
        present_keys,
        risum_asset_map,
        ..Default::default()
    };
    write_raw_sidecar(target_dir, &raw)?;

    let triggers = mod_obj
        .get("trigger")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let (lua_triggers, skeleton_triggers) = extract_triggers_to_lua_and_skeleton(&triggers);
    let lore_raw = mod_obj
        .get("lorebook")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let regex_raw = mod_obj
        .get("regex")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let manifest = WorkspaceManifest {
        format_version: Some(WORKSPACE_FORMAT_VERSION),
        kind: Some(ArtifactKind::Risum),
        name,
        module_id: mod_obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        module_namespace: mod_obj
            .get("namespace")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        low_level_access: mod_obj.get("lowLevelAccess").and_then(|v| v.as_bool()),
        hide_icon: mod_obj.get("hideIcon").and_then(|v| v.as_bool()),
        ..Default::default()
    };

    let doc = WorkspaceDocument {
        workspace_dir: target_dir.to_string_lossy().to_string(),
        kind: ArtifactKind::Risum,
        manifest,
        description: mod_obj
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        first_message: String::new(),
        global_note: String::new(),
        creator_notes: String::new(),
        example_message: String::new(),
        variables: mod_obj
            .get("defaultVariables")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        toggles: mod_obj
            .get("customModuleToggle")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        background_html: mod_obj
            .get("backgroundEmbedding")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        greetings: Vec::new(),
        lorebook: parse_risu_lore_entries(&lore_raw),
        lua_triggers,
        regex_scripts: parse_regex_entries(&regex_raw),
        trigger_scripts: skeleton_triggers,
        prompts: Vec::new(),
        assets: Vec::new(),
    };

    save_workspace(target_dir, &doc)?;
    let loaded = load_workspace(target_dir)?;
    Ok(summarize(&loaded))
}

fn unpack_risup_archive(
    archive: RisupArchive,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<WorkspaceSummary> {
    let preset = archive.preset.as_object().cloned().unwrap_or_default();
    let name = preset
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_string();

    let mut prompt_template_stringified = false;
    let prompts_raw: Vec<Value> = match preset.get("promptTemplate") {
        Some(Value::Array(arr)) => arr.clone(),
        Some(Value::String(s)) => {
            prompt_template_stringified = true;
            serde_json::from_str::<Vec<Value>>(s).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let regex_raw = preset
        .get("regex")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let formatting_order: Vec<Value> = preset
        .get("formatingOrder")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut residual_preset = archive.preset.clone();
    let mut present_keys = BTreeSet::new();
    strip_promoted_risup(&mut residual_preset, &mut present_keys);

    let raw = RawSidecar {
        residual_version: RESIDUAL_FORMAT_VERSION,
        kind: Some(ArtifactKind::Risup),
        preset: Some(residual_preset),
        present_keys,
        risup_prompt_template_stringified: prompt_template_stringified,
        risup_envelope: archive.envelope_extras,
        risup_compression: archive.compression_mode,
        ..Default::default()
    };
    write_raw_sidecar(target_dir, &raw)?;

    let manifest = WorkspaceManifest {
        format_version: Some(WORKSPACE_FORMAT_VERSION),
        kind: Some(ArtifactKind::Risup),
        name,
        temperature: preset.get("temperature").and_then(|v| v.as_f64()),
        max_context: preset.get("maxContext").and_then(|v| v.as_i64()),
        max_response: preset.get("maxResponse").and_then(|v| v.as_i64()),
        frequency_penalty: preset.get("frequencyPenalty").and_then(|v| v.as_f64()),
        presence_penalty: preset.get("PresensePenalty").and_then(|v| v.as_f64()),
        ai_model: preset
            .get("aiModel")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string()),
        formatting_order,
        ..Default::default()
    };

    let doc = WorkspaceDocument {
        workspace_dir: target_dir.to_string_lossy().to_string(),
        kind: ArtifactKind::Risup,
        manifest,
        description: preset
            .get("mainPrompt")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        first_message: preset
            .get("jailbreak")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        global_note: preset
            .get("globalNote")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        creator_notes: String::new(),
        example_message: String::new(),
        variables: preset
            .get("templateDefaultVariables")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        toggles: preset
            .get("customPromptTemplateToggle")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        background_html: String::new(),
        greetings: Vec::new(),
        lorebook: Vec::new(),
        lua_triggers: Vec::new(),
        regex_scripts: parse_regex_entries(&regex_raw),
        trigger_scripts: Vec::new(),
        prompts: parse_prompt_blocks(&prompts_raw),
        assets: Vec::new(),
    };

    save_workspace(target_dir, &doc)?;
    let loaded = load_workspace(target_dir)?;
    Ok(summarize(&loaded))
}

pub fn pack_to_bytes(workspace_dir: &Path) -> Result<(String, ArtifactKind, Vec<u8>)> {
    let doc = load_workspace(workspace_dir)?;
    let raw = read_raw_sidecar(workspace_dir);
    let bytes = match doc.kind {
        ArtifactKind::Charx => pack_charx(workspace_dir, &doc, &raw)?,
        ArtifactKind::Risum => pack_risum(workspace_dir, &doc, &raw)?,
        ArtifactKind::Risup => pack_risup(&doc, &raw)?,
    };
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
    let raw = read_raw_sidecar(workspace_dir);

    let bytes = match doc.kind {
        ArtifactKind::Charx => pack_charx(workspace_dir, &doc, &raw)?,
        ArtifactKind::Risum => pack_risum(workspace_dir, &doc, &raw)?,
        ArtifactKind::Risup => pack_risup(&doc, &raw)?,
    };

    write_atomic(output_file, &bytes)?;

    Ok(PackReport {
        output_path: output_file.to_string_lossy().to_string(),
        kind: doc.kind,
        byte_size: bytes.len() as u64,
        lorebook_count: doc.lorebook.len(),
        regex_count: doc.regex_scripts.len(),
        asset_count: doc.assets.len(),
    })
}

pub fn build_charx_doc_values(doc: &WorkspaceDocument, raw: &RawSidecar) -> (Value, Value) {
    let mut card = raw.card.clone().unwrap_or_else(|| {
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
        .map(|(i, e)| risu_lore_to_ccv3(e, i))
        .collect();
    let regex_vals: Vec<Value> = doc.regex_scripts.iter().map(regex_item_to_value).collect();
    let merged_triggers = rebuild_triggers(&doc.lua_triggers, &doc.trigger_scripts);

    if let Some(root) = card.as_object_mut() {
        root.entry("spec")
            .or_insert_with(|| Value::String("chara_card_v3".into()));
        root.entry("spec_version")
            .or_insert_with(|| Value::String("3.0".into()));
        let data = root
            .entry("data")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .unwrap();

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
        data.insert(
            "character_version".into(),
            Value::String(doc.manifest.version.clone()),
        );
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

        let exts = data
            .entry("extensions")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .unwrap();
        let risuai = exts
            .entry("risuai")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .unwrap();
        risuai.insert(
            "backgroundHTML".into(),
            Value::String(doc.background_html.clone()),
        );
        risuai.insert(
            "defaultVariables".into(),
            Value::String(doc.variables.clone()),
        );
        risuai.insert("customScripts".into(), Value::Array(regex_vals.clone()));
        risuai.remove("triggerscript");
        risuai.remove("virtualscript");
    }

    let mut module_json = raw.module_json.clone().unwrap_or_else(|| {
        json!({
            "type": "risuModule",
            "module": {
                "name": format!("{} Module", doc.manifest.name),
                "description": format!("Module for {}", doc.manifest.name),
                "id": doc.manifest.module_id.clone().unwrap_or_else(|| Uuid::new_v4().to_string()),
                "trigger": [],
                "regex": [],
                "lorebook": [],
                "assets": []
            }
        })
    });
    if let Some(m) = module_json.get_mut("module").and_then(|v| v.as_object_mut()) {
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
        if !doc.toggles.is_empty() || raw.present_keys.contains("charx.module.customModuleToggle") {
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
    let mut module_json = raw.module_json.clone().unwrap_or_else(|| {
        json!({
            "type": "risuModule",
            "module": {
                "name": doc.manifest.name.clone(),
                "description": doc.description.clone(),
                "id": doc.manifest.module_id.clone().unwrap_or_else(|| Uuid::new_v4().to_string()),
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
    }

    module_json
}

fn pack_risum(workspace_dir: &Path, doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
    let mut module_json = build_risum_doc_value(doc, raw);

    let mut asset_tuples: Vec<Value> = Vec::new();
    let mut asset_buffers: Vec<Vec<u8>> = Vec::new();

    let mut seen_paths = HashSet::new();
    for rec in &raw.risum_asset_map {
        let full = workspace_dir.join(rec.file_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if full.exists() {
            let bytes = fs::read(&full)?;
            seen_paths.insert(rec.file_path.clone());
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
    let mut preset = raw.preset.clone().unwrap_or_else(|| json!({}));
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

        let prompt_arr = Value::Array(doc.prompts.iter().map(prompt_block_to_value).collect());
        if raw.risup_prompt_template_stringified {
            obj.insert(
                "promptTemplate".into(),
                Value::String(serde_json::to_string(&prompt_arr).unwrap_or_else(|_| "[]".into())),
            );
        } else {
            obj.insert("promptTemplate".into(), prompt_arr);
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
