use crate::{
    codec_charx::{
        ccv3_lore_to_risu, detect_magic_ext, extract_charx_file_streaming, normalize_zip_path,
        parse_charx_bytes, parse_json_card, parse_png_card, sanitize_rel_path, CharxArchive,
        CharxAsset, StreamedCharxMeta,
    },
    codec_risum::{
        extract_risum_asset_streaming, inspect_risum_file, parse_risum, peek_risum_asset_magic,
    },
    codec_risup::{parse_risup, RisupArchive, RisupCompressionMode},
    diagnose::parallel_map,
    workspace::{
        mappers::{parse_prompt_blocks, parse_regex_entries, parse_risu_lore_entries},
        materialize::{save_workspace_incremental, write_raw_sidecar},
        model::{
            ArtifactKind, GreetingItem, PromptBlockItem, RawSidecar, RisumAssetRecord,
            WorkspaceDocument, WorkspaceManifest, WorkspaceSummary, RESIDUAL_FORMAT_VERSION,
            WORKSPACE_FORMAT_VERSION,
        },
        residual::{strip_promoted_charx, strip_promoted_risum, strip_promoted_risup},
        slug::{assign_stable_filename, sanitize_slug, write_atomic},
        triggers::extract_triggers_to_lua_and_skeleton,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::Path,
};
use uuid::Uuid;

fn summary_with_asset_count(doc: &WorkspaceDocument, asset_count: usize) -> WorkspaceSummary {
    WorkspaceSummary {
        workspace_dir: doc.workspace_dir.clone(),
        kind: doc.kind,
        name: doc.manifest.name.clone(),
        lorebook_count: doc.lorebook.len(),
        greeting_count: doc.greetings.len(),
        regex_count: doc.regex_scripts.len(),
        prompt_count: doc.prompts.len(),
        asset_count,
    }
}

pub fn init_workspace(
    workspace_dir: &Path,
    kind: ArtifactKind,
    name: &str,
) -> Result<WorkspaceDocument> {
    super::require_empty_target(workspace_dir)?;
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
        module_id: if matches!(kind, ArtifactKind::Charx | ArtifactKind::Risum) {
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
        scenario: String::new(),
        personality: String::new(),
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
        illustration_profiles: None,
        translation_guide: None,
    };

    let raw = RawSidecar {
        residual_version: RESIDUAL_FORMAT_VERSION,
        kind: Some(kind),
        ..Default::default()
    };
    write_raw_sidecar(workspace_dir, &raw)?;
    let report = save_workspace_incremental(workspace_dir, None, &doc)?;
    Ok(report.document)
}

pub fn unpack_bytes_to_dir(
    ext: &str,
    fallback_name: &str,
    bytes: &[u8],
    target_dir: &Path,
) -> Result<WorkspaceSummary> {
    fs::create_dir_all(target_dir)?;
    super::require_empty_target(target_dir)?;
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
    super::require_empty_target(target_dir)?;
    let ext = source_file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let fallback_name = source_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    match ext.as_str() {
        "charx" => {
            let (summary, _) =
                unpack_charx_file_streaming(source_file, target_dir, fallback_name)?;
            Ok(summary)
        }
        "risum" => {
            let (summary, _, _) =
                unpack_risum_file_streaming(source_file, target_dir, fallback_name)?;
            Ok(summary)
        }
        _ => {
            let bytes = fs::read(source_file)?;
            unpack_bytes_to_dir(&ext, fallback_name, &bytes, target_dir)
        }
    }
}

pub(crate) fn unpack_charx_file_streaming(
    source_file: &Path,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<(WorkspaceSummary, StreamedCharxMeta)> {
    fs::create_dir_all(target_dir)?;
    let meta = extract_charx_file_streaming(source_file, target_dir)?;
    let summary = unpack_charx_metadata(
        &meta.card,
        meta.module_json.as_ref(),
        &meta.risum_assets,
        &meta.x_meta,
        &meta.extra_entries,
        meta.asset_hashes.len(),
        target_dir,
        fallback_name,
    )?;
    Ok((summary, meta))
}

#[allow(clippy::too_many_arguments)]
fn unpack_charx_metadata(
    card: &Value,
    module_json: Option<&Value>,
    risum_assets: &[Vec<u8>],
    x_meta: &BTreeMap<String, Value>,
    extra_entries: &[CharxAsset],
    written_asset_count: usize,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<WorkspaceSummary> {
    let data = card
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
    let mod_obj = module_json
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

    let mut residual_card = card.clone();
    let mut residual_module = module_json.cloned();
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
        x_meta: x_meta.clone(),
        extra_entries_b64: extra_entries
            .iter()
            .map(|e| (normalize_zip_path(&e.path), B64.encode(&e.data)))
            .collect(),
        risum_asset_map: Vec::new(),
        charx_risum_assets_b64: risum_assets.iter().map(|b| B64.encode(b)).collect(),
    };
    write_raw_sidecar(target_dir, &raw)?;

    let manifest = WorkspaceManifest {
        format_version: Some(WORKSPACE_FORMAT_VERSION),
        kind: Some(ArtifactKind::Charx),
        name,
        version: match data.get("character_version") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        },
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
        module_namespace: risu_ext
            .get("moduleNamespace")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                mod_obj
                    .get("namespace")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
            })
            .map(|s| s.to_string()),
        low_level_access: risu_ext
            .get("lowLevelAccess")
            .and_then(|v| v.as_bool())
            .or_else(|| mod_obj.get("lowLevelAccess").and_then(|v| v.as_bool())),
        hide_icon: risu_ext
            .get("hideChatIcon")
            .and_then(|v| v.as_bool())
            .or_else(|| mod_obj.get("hideIcon").and_then(|v| v.as_bool())),
        ..Default::default()
    };

    let doc = WorkspaceDocument {
        workspace_dir: target_dir.to_string_lossy().to_string(),
        kind: ArtifactKind::Charx,
        manifest,
        scenario: data.get("scenario").and_then(Value::as_str).unwrap_or_default().into(),
        personality: data.get("personality").and_then(Value::as_str).unwrap_or_default().into(),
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
        toggles: risu_ext
            .get("toggles")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                mod_obj
                    .get("customModuleToggle")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| risu_ext.get("toggles").and_then(|v| v.as_str()))
            .or_else(|| mod_obj.get("customModuleToggle").and_then(|v| v.as_str()))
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
        illustration_profiles: data
            .get("extensions")
            .and_then(|v| v.get("uimori"))
            .and_then(|v| v.get("illustrationProfiles"))
            .and_then(|v| v.as_array())
            .cloned(),
        translation_guide: data
            .get("extensions")
            .and_then(|v| v.get("uimori"))
            .and_then(|v| v.get("translationGuide"))
            .filter(|v| v.is_object())
            .cloned(),
    };

    let report = save_workspace_incremental(target_dir, None, &doc)?;
    Ok(summary_with_asset_count(
        &report.document,
        written_asset_count,
    ))
}

pub(crate) fn unpack_charx_archive(
    archive: CharxArchive,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<WorkspaceSummary> {
    let mut written_asset_paths: HashSet<String> = HashSet::new();
    for asset in &archive.assets {
        let safe_rel = sanitize_rel_path(&normalize_zip_path(&asset.path))?;
        if !safe_rel.starts_with("assets/") {
            return Err(UifumiError::Format(format!(
                "허용되지 않은 에셋 경로입니다: {safe_rel}"
            )));
        }
        let dest = target_dir.join(safe_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        write_atomic(&dest, &asset.data)?;
        written_asset_paths.insert(safe_rel);
    }

    unpack_charx_metadata(
        &archive.card,
        archive.module_json.as_ref(),
        &archive.risum_assets,
        &archive.x_meta,
        &archive.extra_entries,
        written_asset_paths.len(),
        target_dir,
        fallback_name,
    )
}

pub(crate) fn unpack_risum_file_streaming(
    source_file: &Path,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<(WorkspaceSummary, Value, BTreeMap<String, String>)> {
    fs::create_dir_all(target_dir)?;
    let layout = inspect_risum_file(source_file)?;
    let mod_obj = layout
        .module_json
        .get("module")
        .unwrap_or(&layout.module_json)
        .as_object()
        .cloned()
        .unwrap_or_default();
    let tuples = mod_obj
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut risum_asset_map = Vec::with_capacity(layout.asset_spans.len());
    let mut jobs: Vec<(usize, u64, u32, String)> = Vec::with_capacity(layout.asset_spans.len());
    let mut used_asset_paths = HashSet::new();

    if !layout.asset_spans.is_empty() {
        fs::create_dir_all(target_dir.join("assets"))?;
    }

    for (idx, &(offset, len)) in layout.asset_spans.iter().enumerate() {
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
        let ext = match tuple
            .and_then(|t| t.get(2))
            .and_then(|v| v.as_str())
            .and_then(crate::codec_charx::sanitize_ext)
        {
            Some(e) => e,
            None => {
                let head = peek_risum_asset_magic(source_file, offset, len)?;
                detect_magic_ext(&head[..(len as usize).min(head.len())]).to_string()
            }
        };
        let slug = sanitize_slug(&asset_name, &format!("asset_{idx:04}"));
        let fname = assign_stable_filename(
            "",
            "assets",
            &slug,
            &ext,
            &format!("a{idx}"),
            &mut used_asset_paths,
            false,
        );
        let rel = sanitize_rel_path(&format!("assets/{fname}"))?;
        if !rel.starts_with("assets/") {
            return Err(UifumiError::Format(format!(
                "허용되지 않은 에셋 경로입니다: {rel}"
            )));
        }
        jobs.push((idx, offset, len, rel.clone()));
        risum_asset_map.push(RisumAssetRecord {
            file_path: rel,
            name: asset_name,
            uri,
            ext,
        });
    }

    let extracted: Vec<Result<(String, String)>> = parallel_map(&jobs, |(idx, offset, len, rel)| {
        let dst = target_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        let hash = extract_risum_asset_streaming(source_file, *offset, *len, &dst)?;
        Ok((format!("asset[{idx}]"), hash))
    });
    let mut asset_hashes = BTreeMap::new();
    for item in extracted {
        let (k, h) = item?;
        asset_hashes.insert(k, h);
    }

    let summary = unpack_risum_metadata(
        &layout.module_json,
        risum_asset_map,
        target_dir,
        fallback_name,
    )?;
    Ok((summary, layout.module_json, asset_hashes))
}

fn unpack_risum_metadata(
    module_json: &Value,
    risum_asset_map: Vec<RisumAssetRecord>,
    target_dir: &Path,
    fallback_name: &str,
) -> Result<WorkspaceSummary> {
    let mod_obj = module_json
        .get("module")
        .unwrap_or(module_json)
        .as_object()
        .cloned()
        .unwrap_or_default();

    let name = mod_obj
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_name)
        .to_string();

    let asset_count = risum_asset_map.len();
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
        scenario: String::new(),
        personality: String::new(),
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
        illustration_profiles: mod_obj
            .get("extensions")
            .and_then(|v| v.get("uimori"))
            .and_then(|v| v.get("illustrationProfiles"))
            .and_then(|v| v.as_array())
            .cloned(),
        translation_guide: mod_obj
            .get("extensions")
            .and_then(|v| v.get("uimori"))
            .and_then(|v| v.get("translationGuide"))
            .filter(|v| v.is_object())
            .cloned(),
    };

    let report = save_workspace_incremental(target_dir, None, &doc)?;
    Ok(summary_with_asset_count(&report.document, asset_count))
}

pub(crate) fn unpack_risum_archive(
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
            .and_then(crate::codec_charx::sanitize_ext)
            .unwrap_or_else(|| detect_magic_ext(bytes).to_string());
        let slug = sanitize_slug(&asset_name, &format!("asset_{idx:04}"));
        let fname = assign_stable_filename(
            "",
            "assets",
            &slug,
            &ext,
            &format!("a{idx}"),
            &mut used_asset_paths,
            false,
        );
        let rel = sanitize_rel_path(&format!("assets/{fname}"))?;
        if !rel.starts_with("assets/") {
            return Err(UifumiError::Format(format!(
                "허용되지 않은 에셋 경로입니다: {rel}"
            )));
        }
        write_atomic(&target_dir.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)), bytes)?;
        risum_asset_map.push(RisumAssetRecord {
            file_path: rel,
            name: asset_name,
            uri,
            ext,
        });
    }

    unpack_risum_metadata(&module_json, risum_asset_map, target_dir, fallback_name)
}

pub(crate) fn unpack_risup_archive(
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
        scenario: String::new(),
        personality: String::new(),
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
        illustration_profiles: None,
        translation_guide: None,
    };

    let report = save_workspace_incremental(target_dir, None, &doc)?;
    Ok(summary_with_asset_count(&report.document, 0))
}
