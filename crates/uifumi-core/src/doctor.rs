use crate::{
    codec_charx::{
        ccv3_lore_to_risu, normalize_regex_entry, normalize_zip_path, parse_charx_bytes,
        parse_json_card, parse_png_card, sanitize_rel_path, CharxArchive,
    },
    codec_risum::parse_risum,
    codec_risup::{build_risup, parse_risup, RisupArchive},
    diagnose::parallel_map,
    frontmatter::normalize_lf,
    sha256_file_hex, sha256_hex,
    workspace::{
        build_charx_doc_values, build_risum_doc_value, build_risup_doc_value, load_workspace,
        pack_to_bytes, read_raw_sidecar, save_workspace, unpack_bytes_to_dir,
        unpack_charx_archive, unpack_charx_file_streaming, unpack_risum_file_streaming,
        unpack_risup_archive, ArtifactKind, RawSidecar, WorkspaceDocument, WorkspaceSummary,
    },
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RoundtripDrift {
    pub pointer: String,
    pub expected: String,
    pub actual: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RoundtripReport {
    pub ok: bool,
    pub kind: ArtifactKind,
    pub source_label: String,
    pub asset_count: usize,
    pub drifts: Vec<RoundtripDrift>,
    pub asset_mismatches: Vec<String>,
}

fn normalize_json_lf(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(normalize_lf(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(normalize_json_lf).collect()),
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                out.insert(k.clone(), normalize_json_lf(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn summarize_val(v: &Value) -> String {
    let s = match v {
        Value::String(st) => format!("{st:?}"),
        other => other.to_string(),
    };
    if s.chars().count() > 96 {
        let head: String = s.chars().take(92).collect();
        format!("{head}...")
    } else {
        s
    }
}

fn diff_json_values(
    pointer: &str,
    expected: &Value,
    actual: &Value,
    drifts: &mut Vec<RoundtripDrift>,
    max_drifts: usize,
) {
    if drifts.len() >= max_drifts {
        return;
    }
    if expected == actual {
        return;
    }
    match (expected, actual) {
        (Value::Object(em), Value::Object(am)) => {
            let keys: BTreeSet<&String> = em.keys().chain(am.keys()).collect();
            for k in keys {
                if drifts.len() >= max_drifts {
                    break;
                }
                let child_ptr = format!("{pointer}/{}", k.replace('~', "~0").replace('/', "~1"));
                match (em.get(k), am.get(k)) {
                    (Some(ev), Some(av)) => diff_json_values(&child_ptr, ev, av, drifts, max_drifts),
                    (Some(ev), None) => {
                        if !is_benign_empty_default(k, ev) {
                            drifts.push(RoundtripDrift {
                                pointer: child_ptr,
                                expected: summarize_val(ev),
                                actual: "<없음>".into(),
                            });
                        }
                    }
                    (None, Some(av)) => {
                        if !is_benign_empty_default(k, av) {
                            drifts.push(RoundtripDrift {
                                pointer: child_ptr,
                                expected: "<없음>".into(),
                                actual: summarize_val(av),
                            });
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        (Value::Array(ea), Value::Array(aa)) => {
            let max_len = ea.len().max(aa.len());
            for i in 0..max_len {
                if drifts.len() >= max_drifts {
                    break;
                }
                let child_ptr = format!("{pointer}/{i}");
                match (ea.get(i), aa.get(i)) {
                    (Some(ev), Some(av)) => diff_json_values(&child_ptr, ev, av, drifts, max_drifts),
                    (Some(ev), None) => drifts.push(RoundtripDrift {
                        pointer: child_ptr,
                        expected: summarize_val(ev),
                        actual: "<없음>".into(),
                    }),
                    (None, Some(av)) => drifts.push(RoundtripDrift {
                        pointer: child_ptr,
                        expected: "<없음>".into(),
                        actual: summarize_val(av),
                    }),
                    (None, None) => {}
                }
            }
        }
        (Value::Number(en), Value::Number(an)) => {
            let same_num = match (en.as_f64(), an.as_f64()) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => false,
            };
            if !same_num {
                drifts.push(RoundtripDrift {
                    pointer: pointer.to_string(),
                    expected: summarize_val(expected),
                    actual: summarize_val(actual),
                });
            }
        }
        _ => {
            drifts.push(RoundtripDrift {
                pointer: pointer.to_string(),
                expected: summarize_val(expected),
                actual: summarize_val(actual),
            });
        }
    }
}

fn is_benign_empty_default(key: &str, val: &Value) -> bool {
    match (key, val) {
        (
            "flag" | "secondkey" | "comment" | "creator" | "character_version" | "mes_example"
            | "creator_notes" | "post_history_instructions" | "backgroundHTML"
            | "defaultVariables" | "customModuleToggle" | "toggles" | "backgroundEmbedding" | "folder"
            | "text" | "innerFormat",
            Value::String(s),
        ) => s.is_empty(),
        (
            "innerFormat" | "scanDepth" | "caseSensitive" | "matchWholeWords" | "useGroupScoring"
            | "role",
            Value::Null,
        ) => true,
        (
            "tags" | "alternate_greetings" | "customScripts" | "lorebook" | "regex" | "trigger"
            | "conditions" | "assets",
            Value::Array(a),
        ) => a.is_empty(),
        (
            "ableFlag" | "alwaysActive" | "selective" | "useRegex" | "lowLevelAccess"
            | "hideChatIcon",
            Value::Bool(false),
        ) => true,
        ("enabled" | "useProbability", Value::Bool(true)) => true,
        ("depth" | "selectiveLogic", Value::Number(n)) if n.as_i64() == Some(0) => true,
        ("probability" | "insertorder", Value::Number(n)) if n.as_i64() == Some(100) => true,
        ("position", Value::String(s)) if s == "before_char" => true,
        ("mode", Value::String(s)) if s == "normal" => true,
        ("id", Value::String(s)) if s.starts_with("lore_") => true,
        ("presetVersion", Value::Number(n)) if n.as_i64() == Some(2) => true,
        ("type", Value::String(s)) if s == "preset" => true,
        _ => false,
    }
}

fn canonicalize_lore_entry(entry: &Value) -> Value {
    let mut norm = normalize_json_lf(entry);
    if let Some(obj) = norm.as_object_mut() {
        for field in ["key", "secondkey"] {
            if let Some(Value::Array(arr)) = obj.get(field).cloned() {
                let joined = arr
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                obj.insert(field.into(), Value::String(joined));
            }
        }
        obj.remove("__uifumi_ccv3_id_str__");
        if let Some(Value::Object(ext)) = obj.get_mut("extensions") {
            ext.remove("displayIndex");
        }
    }
    norm
}

fn canonicalize_regex_list(arr: &[Value]) -> Value {
    let items: Vec<Value> = arr
        .iter()
        .map(|v| {
            let mut copy = normalize_json_lf(v);
            normalize_regex_entry(&mut copy);
            copy
        })
        .collect();
    Value::Array(items)
}

fn canonicalize_trigger_list(arr: &[Value]) -> Value {
    Value::Array(arr.iter().map(normalize_json_lf).collect())
}

fn canonicalize_charx_meta(
    raw_card: &Value,
    raw_module_json: Option<&Value>,
    x_meta: &BTreeMap<String, Value>,
    compare_module_identity: bool,
) -> Value {
    let mut card = normalize_json_lf(raw_card);
    let mod_obj = raw_module_json
        .map(normalize_json_lf)
        .and_then(|m| m.get("module").cloned().or(Some(m)))
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();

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

    let lore_raw: Vec<Value> = if let Some(arr) = mod_obj.get("lorebook").and_then(|v| v.as_array())
    {
        arr.iter().map(canonicalize_lore_entry).collect()
    } else if let Some(arr) = data
        .get("character_book")
        .and_then(|v| v.get("entries"))
        .and_then(|v| v.as_array())
    {
        arr.iter()
            .map(|e| canonicalize_lore_entry(&ccv3_lore_to_risu(e)))
            .collect()
    } else {
        Vec::new()
    };

    let regex_raw: Vec<Value> = mod_obj
        .get("regex")
        .and_then(|v| v.as_array())
        .or_else(|| risu_ext.get("customScripts").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();

    let triggers_raw: Vec<Value> = mod_obj
        .get("trigger")
        .and_then(|v| v.as_array())
        .or_else(|| risu_ext.get("triggerscript").and_then(|v| v.as_array()))
        .cloned()
        .unwrap_or_default();

    let effective_lla = risu_ext
        .get("lowLevelAccess")
        .and_then(|v| v.as_bool())
        .or_else(|| mod_obj.get("lowLevelAccess").and_then(|v| v.as_bool()));

    if let Some(d) = card.get_mut("data").and_then(|v| v.as_object_mut()) {
        d.remove("character_book");
        d.remove("assets");
        if let Some(ext) = d
            .get_mut("extensions")
            .and_then(|v| v.get_mut("risuai"))
            .and_then(|v| v.as_object_mut())
        {
            ext.remove("triggerscript");
            ext.remove("virtualscript");
            ext.remove("customScripts");
        }
        if let Some(lla) = effective_lla {
            let exts = d
                .entry("extensions")
                .or_insert_with(|| Value::Object(Map::new()));
            if !exts.is_object() {
                *exts = Value::Object(Map::new());
            }
            if let Some(exts_map) = exts.as_object_mut() {
                let risu = exts_map
                    .entry("risuai")
                    .or_insert_with(|| Value::Object(Map::new()));
                if !risu.is_object() {
                    *risu = Value::Object(Map::new());
                }
                if let Some(risu_map) = risu.as_object_mut() {
                    risu_map.insert("lowLevelAccess".into(), Value::Bool(lla));
                }
            }
        }
    }

    let mut clean_mod = mod_obj.clone();
    clean_mod.remove("lorebook");
    clean_mod.remove("regex");
    clean_mod.remove("trigger");
    clean_mod.remove("assets");
    clean_mod.remove("lowLevelAccess");
    if !compare_module_identity {
        clean_mod.remove("id");
        clean_mod.remove("name");
        clean_mod.remove("description");
    }

    json!({
        "card": card,
        "lorebook": lore_raw,
        "regex": canonicalize_regex_list(&regex_raw),
        "trigger": canonicalize_trigger_list(&triggers_raw),
        "module_extras": Value::Object(clean_mod),
        "x_meta": x_meta,
    })
}

fn canonicalize_charx(
    archive: &CharxArchive,
    compare_module_identity: bool,
) -> (Value, BTreeMap<String, String>) {
    let canonical = canonicalize_charx_meta(
        &archive.card,
        archive.module_json.as_ref(),
        &archive.x_meta,
        compare_module_identity,
    );

    let hashed_assets: Vec<(String, String)> = parallel_map(&archive.assets, |a| {
        (normalize_zip_path(&a.path), sha256_hex(&a.data))
    });
    let mut asset_hashes: BTreeMap<String, String> = hashed_assets.into_iter().collect();
    for e in &archive.extra_entries {
        asset_hashes.insert(
            format!("extra:{}", normalize_zip_path(&e.path)),
            sha256_hex(&e.data),
        );
    }

    (canonical, asset_hashes)
}

fn canonicalize_risum_meta(module_json: &Value) -> Value {
    let norm = normalize_json_lf(module_json);
    let mut mod_obj = norm
        .get("module")
        .unwrap_or(&norm)
        .as_object()
        .cloned()
        .unwrap_or_default();

    if let Some(arr) = mod_obj.get("lorebook").and_then(|v| v.as_array()).cloned() {
        let items: Vec<Value> = arr.iter().map(canonicalize_lore_entry).collect();
        mod_obj.insert("lorebook".into(), Value::Array(items));
    }
    if let Some(arr) = mod_obj.get("regex").and_then(|v| v.as_array()).cloned() {
        mod_obj.insert("regex".into(), canonicalize_regex_list(&arr));
    }
    if let Some(arr) = mod_obj.get("trigger").and_then(|v| v.as_array()).cloned() {
        mod_obj.insert("trigger".into(), canonicalize_trigger_list(&arr));
    }
    Value::Object(mod_obj)
}

fn canonicalize_risum(module_json: &Value, assets: &[Vec<u8>]) -> (Value, BTreeMap<String, String>) {
    let canonical = canonicalize_risum_meta(module_json);
    let hashes: BTreeMap<String, String> = parallel_map(
        &(0..assets.len()).collect::<Vec<_>>(),
        |&idx| (format!("asset[{idx}]"), sha256_hex(&assets[idx])),
    )
    .into_iter()
    .collect();
    (canonical, hashes)
}

fn canonicalize_risup(archive: &crate::codec_risup::RisupArchive) -> Value {
    let mut preset = normalize_json_lf(&archive.preset);
    if let Some(obj) = preset.as_object_mut() {
        if let Some(arr) = obj.get("regex").and_then(|v| v.as_array()).cloned() {
            obj.insert("regex".into(), canonicalize_regex_list(&arr));
        }
        if let Some(Value::String(s)) = obj.get("promptTemplate").cloned() {
            if let Ok(parsed_arr) = serde_json::from_str::<Vec<Value>>(&s) {
                obj.insert("promptTemplate".into(), Value::Array(parsed_arr));
            }
        }
    }
    json!({
        "compression": format!("{:?}", archive.compression_mode),
        "envelope": Value::Object(archive.envelope_extras.clone()),
        "preset": preset,
    })
}

fn compare_asset_maps(
    expected: &BTreeMap<String, String>,
    actual: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut mismatches = Vec::new();
    let keys: BTreeSet<&String> = expected.keys().chain(actual.keys()).collect();
    for k in keys {
        match (expected.get(k), actual.get(k)) {
            (Some(eh), Some(ah)) if eh != ah => {
                mismatches.push(format!("{k}: 해시 불일치 ({eh} != {ah})"));
            }
            (Some(_), None) => mismatches.push(format!("{k}: 왕복 후 에셋 누락")),
            (None, Some(_)) => mismatches.push(format!("{k}: 왕복 후 예기치 않은 에셋 추가")),
            _ => {}
        }
    }
    mismatches
}

fn parse_expected_archive(
    lower_ext: &str,
    bytes: &[u8],
) -> Result<(ArtifactKind, Value, BTreeMap<String, String>, bool)> {
    match lower_ext {
        "charx" | "png" | "json" => {
            let parsed = match lower_ext {
                "png" => parse_png_card(bytes)?,
                "json" => parse_json_card(bytes)?,
                _ => parse_charx_bytes(bytes)?,
            };
            let compare_module_identity = parsed.module_json.is_some();
            let (canon, assets) = canonicalize_charx(&parsed, compare_module_identity);
            Ok((ArtifactKind::Charx, canon, assets, compare_module_identity))
        }
        "risum" => {
            let parsed = parse_risum(bytes)?;
            let (canon, assets) = canonicalize_risum(&parsed.module_json, &parsed.assets);
            Ok((ArtifactKind::Risum, canon, assets, true))
        }
        "risup" => {
            let parsed = parse_risup(bytes)?;
            Ok((
                ArtifactKind::Risup,
                canonicalize_risup(&parsed),
                BTreeMap::new(),
                true,
            ))
        }
        _ => Err(UifumiError::Format(format!(
            "왕복 검증을 지원하지 않는 파일 형식입니다: .{lower_ext}"
        ))),
    }
}

fn compare_canonical(
    kind: ArtifactKind,
    label: &str,
    expected_json: &Value,
    expected_assets: &BTreeMap<String, String>,
    actual_json: &Value,
    actual_assets: &BTreeMap<String, String>,
) -> RoundtripReport {
    let mut drifts = Vec::new();
    diff_json_values("", expected_json, actual_json, &mut drifts, 64);
    let asset_mismatches = compare_asset_maps(expected_assets, actual_assets);

    RoundtripReport {
        ok: drifts.is_empty() && asset_mismatches.is_empty(),
        kind,
        source_label: label.to_string(),
        asset_count: expected_assets.len(),
        drifts,
        asset_mismatches,
    }
}

fn canonicalize_workspace_doc_in_memory(
    workspace_dir: &Path,
    doc: &WorkspaceDocument,
    raw: &RawSidecar,
    compare_module_identity: bool,
) -> Result<(Value, BTreeMap<String, String>)> {
    match doc.kind {
        ArtifactKind::Charx => {
            let (card, module_json) = build_charx_doc_values(doc, raw);
            let canonical = canonicalize_charx_meta(
                &card,
                Some(&module_json),
                &raw.x_meta,
                compare_module_identity,
            );

            let disk_hashes: Vec<Result<(String, String)>> = parallel_map(&doc.assets, |a| {
                let norm = normalize_zip_path(&a.path);
                let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                let hash = sha256_file_hex(&full)?;
                Ok((norm, hash))
            });
            let mut asset_hashes = BTreeMap::new();
            for item in disk_hashes {
                let (path, hash) = item?;
                asset_hashes.insert(path, hash);
            }
            for (p, b64) in &raw.extra_entries_b64 {
                if let Ok(data) = B64.decode(b64) {
                    asset_hashes.insert(format!("extra:{}", normalize_zip_path(p)), sha256_hex(&data));
                }
            }
            Ok((canonical, asset_hashes))
        }
        ArtifactKind::Risum => {
            let mut module_json = build_risum_doc_value(doc, raw);
            let mut asset_tuples: Vec<Value> = Vec::new();
            let mut asset_paths: Vec<(usize, PathBuf)> = Vec::new();
            let mut seen_paths = HashSet::new();

            for rec in &raw.risum_asset_map {
                let safe_rel = sanitize_rel_path(&rec.file_path)?;
                let full = workspace_dir.join(safe_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if full.exists() {
                    let idx = asset_paths.len();
                    seen_paths.insert(safe_rel);
                    asset_tuples.push(json!([rec.name, rec.uri, rec.ext]));
                    asset_paths.push((idx, full));
                }
            }
            for a in &doc.assets {
                if seen_paths.contains(&a.path) {
                    continue;
                }
                let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                let idx = asset_paths.len();
                asset_tuples.push(json!([a.name, "", a.ext]));
                asset_paths.push((idx, full));
            }

            let target_mod = if module_json.get("module").is_some() {
                module_json.get_mut("module")
            } else {
                Some(&mut module_json)
            };
            if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
                m.insert("assets".into(), Value::Array(asset_tuples));
            }

            let hashed: Vec<Result<(String, String)>> = parallel_map(&asset_paths, |(idx, path)| {
                Ok((format!("asset[{idx}]"), sha256_file_hex(path)?))
            });
            let mut asset_hashes = BTreeMap::new();
            for item in hashed {
                let (k, h) = item?;
                asset_hashes.insert(k, h);
            }

            Ok((canonicalize_risum_meta(&module_json), asset_hashes))
        }
        ArtifactKind::Risup => {
            let preset = build_risup_doc_value(doc, raw);
            let repacked = build_risup(&RisupArchive {
                preset,
                envelope_extras: raw.risup_envelope.clone(),
                compression_mode: raw.risup_compression,
            })?;
            let reparsed = parse_risup(&repacked)?;
            Ok((canonicalize_risup(&reparsed), BTreeMap::new()))
        }
    }
}

pub fn unpack_and_verify_fast(
    source_path: &Path,
    target_dir: &Path,
) -> Result<(WorkspaceSummary, WorkspaceDocument, RoundtripReport)> {
    let lower_ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let fallback_name = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    fs::create_dir_all(target_dir)?;

    match lower_ext.as_str() {
        "charx" => {
            let (summary, meta) =
                unpack_charx_file_streaming(source_path, target_dir, fallback_name)?;
            let compare_module_identity = meta.module_json.is_some();
            let expected_json = canonicalize_charx_meta(
                &meta.card,
                meta.module_json.as_ref(),
                &meta.x_meta,
                compare_module_identity,
            );
            let mut expected_assets = meta.asset_hashes;
            for e in &meta.extra_entries {
                expected_assets.insert(
                    format!("extra:{}", normalize_zip_path(&e.path)),
                    sha256_hex(&e.data),
                );
            }

            let doc = load_workspace(target_dir)?;
            let raw = read_raw_sidecar(target_dir);
            let (card, module_json) = build_charx_doc_values(&doc, &raw);
            let actual_json = canonicalize_charx_meta(
                &card,
                Some(&module_json),
                &raw.x_meta,
                compare_module_identity,
            );

            let disk_paths: HashSet<String> = doc
                .assets
                .iter()
                .map(|a| normalize_zip_path(&a.path))
                .collect();
            let mut actual_assets = BTreeMap::new();
            for (k, h) in &expected_assets {
                if !k.starts_with("extra:") && disk_paths.contains(k) {
                    actual_assets.insert(k.clone(), h.clone());
                }
            }
            for path in &disk_paths {
                if !actual_assets.contains_key(path) {
                    let full = target_dir.join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
                    actual_assets.insert(path.clone(), sha256_file_hex(&full)?);
                }
            }
            for (p, b64) in &raw.extra_entries_b64 {
                if let Ok(data) = B64.decode(b64) {
                    actual_assets.insert(format!("extra:{}", normalize_zip_path(p)), sha256_hex(&data));
                }
            }

            let report = compare_canonical(
                ArtifactKind::Charx,
                &source_path.display().to_string(),
                &expected_json,
                &expected_assets,
                &actual_json,
                &actual_assets,
            );
            Ok((summary, doc, report))
        }
        "risum" => {
            let (summary, module_json, expected_assets) =
                unpack_risum_file_streaming(source_path, target_dir, fallback_name)?;
            let expected_json = canonicalize_risum_meta(&module_json);

            let doc = load_workspace(target_dir)?;
            let raw = read_raw_sidecar(target_dir);
            let mut rebuilt = build_risum_doc_value(&doc, &raw);
            let mut asset_tuples: Vec<Value> = Vec::new();
            let mut actual_assets = BTreeMap::new();
            let mut seen_paths = HashSet::new();
            for (idx, rec) in raw.risum_asset_map.iter().enumerate() {
                let safe_rel = sanitize_rel_path(&rec.file_path)?;
                let full = target_dir.join(safe_rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                if full.exists() {
                    seen_paths.insert(safe_rel);
                    asset_tuples.push(json!([rec.name, rec.uri, rec.ext]));
                    let key = format!("asset[{idx}]");
                    if let Some(h) = expected_assets.get(&key) {
                        actual_assets.insert(key, h.clone());
                    } else {
                        actual_assets.insert(key, sha256_file_hex(&full)?);
                    }
                }
            }
            for a in &doc.assets {
                if seen_paths.contains(&a.path) {
                    continue;
                }
                let full = target_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
                let idx = asset_tuples.len();
                asset_tuples.push(json!([a.name, "", a.ext]));
                actual_assets.insert(format!("asset[{idx}]"), sha256_file_hex(&full)?);
            }
            let target_mod = if rebuilt.get("module").is_some() {
                rebuilt.get_mut("module")
            } else {
                Some(&mut rebuilt)
            };
            if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
                m.insert("assets".into(), Value::Array(asset_tuples));
            }
            let actual_json = canonicalize_risum_meta(&rebuilt);
            let report = compare_canonical(
                ArtifactKind::Risum,
                &source_path.display().to_string(),
                &expected_json,
                &expected_assets,
                &actual_json,
                &actual_assets,
            );
            Ok((summary, doc, report))
        }
        "png" | "json" => {
            let bytes = fs::read(source_path)?;
            let archive = if lower_ext == "png" {
                parse_png_card(&bytes)?
            } else {
                parse_json_card(&bytes)?
            };
            let (expected_json, expected_assets) = canonicalize_charx(&archive, false);
            let summary = unpack_charx_archive(archive, target_dir, fallback_name)?;
            let doc = load_workspace(target_dir)?;
            let raw = read_raw_sidecar(target_dir);
            let (actual_json, actual_assets) =
                canonicalize_workspace_doc_in_memory(target_dir, &doc, &raw, false)?;
            let report = compare_canonical(
                ArtifactKind::Charx,
                &source_path.display().to_string(),
                &expected_json,
                &expected_assets,
                &actual_json,
                &actual_assets,
            );
            Ok((summary, doc, report))
        }
        "risup" => {
            let bytes = fs::read(source_path)?;
            let archive = parse_risup(&bytes)?;
            let expected_json = canonicalize_risup(&archive);
            let summary = unpack_risup_archive(archive, target_dir, fallback_name)?;
            let doc = load_workspace(target_dir)?;
            let raw = read_raw_sidecar(target_dir);
            let (actual_json, actual_assets) =
                canonicalize_workspace_doc_in_memory(target_dir, &doc, &raw, true)?;
            let report = compare_canonical(
                ArtifactKind::Risup,
                &source_path.display().to_string(),
                &expected_json,
                &BTreeMap::new(),
                &actual_json,
                &actual_assets,
            );
            Ok((summary, doc, report))
        }
        _ => Err(UifumiError::Format(format!(
            "지원하지 않는 파일 형식입니다: .{lower_ext}"
        ))),
    }
}

fn compare_repacked_bytes(
    kind: ArtifactKind,
    label: &str,
    expected_json: &Value,
    expected_assets: &BTreeMap<String, String>,
    repacked_bytes: &[u8],
    compare_module_identity: bool,
) -> Result<RoundtripReport> {
    let (actual_json, actual_assets) = match kind {
        ArtifactKind::Charx => {
            let reparsed = parse_charx_bytes(repacked_bytes)?;
            canonicalize_charx(&reparsed, compare_module_identity)
        }
        ArtifactKind::Risum => {
            let reparsed = parse_risum(repacked_bytes)?;
            canonicalize_risum(&reparsed.module_json, &reparsed.assets)
        }
        ArtifactKind::Risup => {
            let reparsed = parse_risup(repacked_bytes)?;
            (canonicalize_risup(&reparsed), BTreeMap::new())
        }
    };

    Ok(compare_canonical(
        kind,
        label,
        expected_json,
        expected_assets,
        &actual_json,
        &actual_assets,
    ))
}

pub fn verify_archive_bytes_roundtrip(
    ext: &str,
    label: &str,
    bytes: &[u8],
) -> Result<RoundtripReport> {
    let lower_ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let stage = tempfile::Builder::new().prefix("uifumi_doctor_").tempdir()?;
    let (kind, expected_json, expected_assets, compare_module_identity) =
        parse_expected_archive(&lower_ext, bytes)?;

    unpack_bytes_to_dir(&lower_ext, "doctor_probe", bytes, stage.path())?;
    let loaded = load_workspace(stage.path())?;
    save_workspace(stage.path(), &loaded)?;
    let (_, _, repacked_bytes) = pack_to_bytes(stage.path())?;

    compare_repacked_bytes(
        kind,
        label,
        &expected_json,
        &expected_assets,
        &repacked_bytes,
        compare_module_identity,
    )
}

pub fn verify_unpacked_roundtrip(
    source_path: &Path,
    unpacked_dir: &Path,
) -> Result<RoundtripReport> {
    let bytes = fs::read(source_path)?;
    let lower_ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let (kind, expected_json, expected_assets, compare_module_identity) =
        parse_expected_archive(&lower_ext, &bytes)?;
    let doc = load_workspace(unpacked_dir)?;
    let raw = read_raw_sidecar(unpacked_dir);
    let (actual_json, actual_assets) = canonicalize_workspace_doc_in_memory(
        unpacked_dir,
        &doc,
        &raw,
        compare_module_identity,
    )?;
    Ok(compare_canonical(
        kind,
        &source_path.display().to_string(),
        &expected_json,
        &expected_assets,
        &actual_json,
        &actual_assets,
    ))
}

pub fn verify_archive_roundtrip(source_path: &Path) -> Result<RoundtripReport> {
    let bytes = fs::read(source_path)?;
    let ext = source_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    verify_archive_bytes_roundtrip(ext, &source_path.display().to_string(), &bytes)
}

pub fn verify_workspace_roundtrip(workspace_dir: &Path) -> Result<RoundtripReport> {
    let (fname, kind, bytes) = pack_to_bytes(workspace_dir)?;
    let ext = match kind {
        ArtifactKind::Charx => "charx",
        ArtifactKind::Risum => "risum",
        ArtifactKind::Risup => "risup",
    };
    verify_archive_bytes_roundtrip(
        ext,
        &format!("{} ({fname})", workspace_dir.display()),
        &bytes,
    )
}

pub fn verify_targets_roundtrip_parallel(
    targets: &[ std::path::PathBuf ],
) -> Vec<(std::path::PathBuf, Result<RoundtripReport>)> {
    crate::diagnose::parallel_map(targets, |target| {
        let res = if target.is_dir() {
            verify_workspace_roundtrip(target)
        } else {
            verify_archive_roundtrip(target)
        };
        (target.clone(), res)
    })
}

pub fn format_roundtrip_report_text(report: &RoundtripReport) -> String {
    let status = if report.ok { "PASS" } else { "FAIL" };
    let mut out = format!(
        "[{status}] {} ({:?}, 에셋 {}개, 드리프트 {}건, 에셋 불일치 {}건)\n",
        report.source_label,
        report.kind,
        report.asset_count,
        report.drifts.len(),
        report.asset_mismatches.len()
    );
    for d in &report.drifts {
        out.push_str(&format!(
            "  - {} : expected {} != actual {}\n",
            d.pointer, d.expected, d.actual
        ));
    }
    for m in &report.asset_mismatches {
        out.push_str(&format!("  - [asset] {m}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        codec_charx::{build_charx_bytes, CharxAsset},
        codec_risum::build_risum,
        codec_risup::{build_risup, RisupArchive, RisupCompressionMode},
    };

    #[test]
    fn charx_multi_trigger_lua_mixed_triggers_and_extra_lore_roundtrip_zero_drift() {
        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "다중트리거봇",
                    "description": "테스트 설명",
                    "first_mes": "첫 인사말",
                    "post_history_instructions": "글로벌 노트",
                    "creator_notes": "노트",
                    "mes_example": "",
                    "creator": "우이",
                    "character_version": "2.0",
                    "tags": ["fantasy", "rpg"],
                    "alternate_greetings": ["대체 1", "대체 2"],
                    "character_book": { "entries": [] },
                    "extensions": {
                        "risuai": {
                            "backgroundHTML": "<style>.hud{color:red}</style>",
                            "defaultVariables": "hp=100\nmp=50\n"
                        },
                        "custom_ext": { "keep_me": 42 }
                    }
                }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "다중트리거봇 Module",
                    "description": "Module",
                    "id": "mod-multi-1",
                    "lowLevelAccess": true,
                    "customModuleToggle": "hud=상태창=select=끄기,켜기",
                    "lorebook": [
                        {
                            "key": "folder:f1",
                            "secondkey": "",
                            "comment": "세계관",
                            "content": "",
                            "mode": "folder",
                            "insertorder": 100,
                            "alwaysActive": false,
                            "selective": false,
                            "useRegex": false
                        },
                        {
                            "id": "lore_world",
                            "key": "도서관",
                            "secondkey": "사서",
                            "comment": "고서관 설정",
                            "content": "고서관 본문",
                            "mode": "normal",
                            "folder": "folder:f1",
                            "insertorder": 120,
                            "alwaysActive": false,
                            "selective": true,
                            "useRegex": false,
                            "position": "after_char",
                            "depth": 4,
                            "probability": 80,
                            "selectiveLogic": 1,
                            "useProbability": true,
                            "customLoreFlag": "preserve-me\n\n"
                        }
                    ],
                    "regex": [
                        {
                            "comment": "상태창",
                            "in": "\\[HP:(\\d+)\\]",
                            "out": "<b>$1</b>\n\n",
                            "type": "editdisplay",
                            "flag": "g",
                            "ableFlag": true,
                            "customRegexMeta": 7
                        }
                    ],
                    "trigger": [
                        {
                            "comment": "초기화 스크립트",
                            "type": "start",
                            "conditions": [{ "type": "var", "var": "init", "value": "0", "operator": "=" }],
                            "effect": [{ "type": "triggerlua", "code": "setChatVar('id', 'hp', '100')" }],
                            "lowLevelAccess": true
                        },
                        {
                            "comment": "비루아 조건 트리거",
                            "type": "input",
                            "conditions": [],
                            "effect": [{ "type": "v2SetVar", "var": "turn", "value": "1" }],
                            "lowLevelAccess": false
                        },
                        {
                            "comment": "출력 파서",
                            "type": "output",
                            "conditions": [],
                            "effect": [{ "type": "triggerlua", "code": "-- ===== Parse =====\nlocal x = 1\n\n-- ===== Apply =====\nsetChatVar('id', 'parsed', '1')" }],
                            "lowLevelAccess": false
                        },
                        {
                            "comment": "화면 훅",
                            "type": "display",
                            "conditions": [],
                            "effect": [{ "type": "triggerlua", "code": "listenEdit('editDisplay', function(id, t) return t end)" }],
                            "lowLevelAccess": false
                        }
                    ],
                    "assets": []
                }
            })),
            risum_assets: vec![],
            assets: vec![
                CharxAsset {
                    path: "assets/icon/main.png".into(),
                    data: vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
                },
                CharxAsset {
                    path: "assets/other/smile.webp".into(),
                    data: b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec(),
                },
            ],
            x_meta: BTreeMap::from([("info".into(), json!({ "author": "uifumi" }))]),
            extra_entries: vec![],
        };

        let bytes = build_charx_bytes(&archive).unwrap();
        let report = verify_archive_bytes_roundtrip("charx", "multi.charx", &bytes).unwrap();
        assert!(
            report.ok,
            "unexpected roundtrip drifts: {:?}, assets: {:?}",
            report.drifts, report.asset_mismatches
        );
    }

    #[test]
    fn json_ccv3_card_preserves_depth_position_probability_and_selective_logic() {
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "CCv3카드",
                "description": "설명",
                "first_mes": "안녕",
                "character_book": {
                    "entries": [
                        {
                            "id": "e1",
                            "keys": ["검", "방패"],
                            "secondary_keys": ["전투"],
                            "comment": "전투 규칙",
                            "content": "전투 시 HP가 감소한다",
                            "enabled": false,
                            "insertion_order": 50,
                            "constant": false,
                            "selective": true,
                            "position": "after_char",
                            "use_regex": false,
                            "extensions": {
                                "depth": 3,
                                "probability": 75,
                                "useProbability": true,
                                "selectiveLogic": 2
                            }
                        }
                    ]
                },
                "extensions": { "risuai": {} }
            }
        });
        let bytes = serde_json::to_vec(&card).unwrap();
        let report = verify_archive_bytes_roundtrip("json", "ccv3.json", &bytes).unwrap();
        assert!(report.ok, "drifts: {:?}", report.drifts);
    }

    #[test]
    fn risum_and_risup_roundtrip_zero_drift() {
        let mod_doc = json!({
            "type": "risuModule",
            "module": {
                "name": "모듈",
                "description": "설명",
                "id": "mod-rt-1",
                "lorebook": [],
                "regex": [],
                "trigger": [
                    {
                        "comment": "출력 훅",
                        "type": "output",
                        "conditions": [],
                        "effect": [{ "type": "triggerlua", "code": "setChatVar('id', 'k', 'v')" }],
                        "lowLevelAccess": true
                    }
                ],
                "assets": [["hero", "", "png"], ["bg", "", "webp"]]
            }
        });
        let risum_bytes = build_risum(&mod_doc, &[vec![1, 2, 3], vec![4, 5, 6, 7]]).unwrap();
        let risum_report =
            verify_archive_bytes_roundtrip("risum", "test.risum", &risum_bytes).unwrap();
        assert!(
            risum_report.ok,
            "risum drifts: {:?}, assets: {:?}",
            risum_report.drifts, risum_report.asset_mismatches
        );

        for mode in [
            RisupCompressionMode::Gzip,
            RisupCompressionMode::Zlib,
            RisupCompressionMode::Raw,
        ] {
            let risup_bytes = build_risup(&RisupArchive {
                preset: json!({
                    "name": "프리셋",
                    "temperature": 90,
                    "promptTemplate": [
                        {
                            "type": "plain",
                            "type2": "main",
                            "role": "system",
                            "name": "메인",
                            "innerFormat": "<d>\n{{slot}}\n</d>\n\n",
                            "text": "서술"
                        },
                        { "type": "chat", "rangeStart": 0, "rangeEnd": "end", "customBlockField": true }
                    ],
                    "customPromptTemplateToggle": "m=모드=select=A,B",
                    "templateDefaultVariables": "x=1"
                }),
                envelope_extras: Map::new(),
                compression_mode: mode,
            })
            .unwrap();
            let r = verify_archive_bytes_roundtrip("risup", "test.risup", &risup_bytes).unwrap();
            assert!(r.ok, "risup ({mode:?}) drifts: {:?}", r.drifts);
        }
    }

    #[test]
    fn unpack_and_verify_fast_detects_asset_tampering_without_repacking() {
        let stage = tempfile::tempdir().unwrap();
        let src_charx = stage.path().join("sample.charx");
        let dst_dir = stage.path().join("unpacked");
        let bytes = build_charx_bytes(&CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "FastVerifyBot",
                    "description": "desc",
                    "first_mes": "hi"
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![CharxAsset {
                path: "assets/other/hero.png".into(),
                data: vec![0x89, 0x50, 0x4E, 0x47, 1, 2, 3, 4],
            }],
            x_meta: BTreeMap::new(),
            extra_entries: vec![],
        })
        .unwrap();
        fs::write(&src_charx, &bytes).unwrap();

        let (summary, doc, report) = unpack_and_verify_fast(&src_charx, &dst_dir).unwrap();
        assert_eq!(summary.asset_count, 1);
        assert_eq!(doc.manifest.name, "FastVerifyBot");
        assert!(report.ok, "drifts={:?} assets={:?}", report.drifts, report.asset_mismatches);

        fs::write(dst_dir.join("assets").join("other").join("hero.png"), b"tampered").unwrap();
        let tampered = verify_unpacked_roundtrip(&src_charx, &dst_dir).unwrap();
        assert!(!tampered.ok);
        assert_eq!(tampered.asset_mismatches.len(), 1);
    }

    #[test]
    fn charx_manifest_module_id_and_namespace_write_back_and_doctor_detects_drift() {
        let stage = tempfile::tempdir().unwrap();
        let src = stage.path().join("orig.charx");
        let ws = stage.path().join("ws");

        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": { "name": "ModMetaBot", "description": "d", "first_mes": "hi" }
            }),
            module_json: Some(json!({
                "type": "risuModule",
                "module": {
                    "name": "ModMetaBot Module",
                    "description": "Original Module",
                    "id": "orig-mod-id",
                    "namespace": "orig-ns",
                    "lorebook": [],
                    "regex": [],
                    "trigger": [],
                    "assets": []
                }
            })),
            risum_assets: vec![],
            assets: vec![],
            x_meta: BTreeMap::new(),
            extra_entries: vec![],
        };
        let bytes = build_charx_bytes(&archive).unwrap();
        fs::write(&src, &bytes).unwrap();

        let (_, mut doc, rt) = unpack_and_verify_fast(&src, &ws).unwrap();
        assert!(rt.ok, "drifts: {:?}", rt.drifts);
        assert_eq!(doc.manifest.module_id.as_deref(), Some("orig-mod-id"));
        assert_eq!(doc.manifest.module_namespace.as_deref(), Some("orig-ns"));

        doc.manifest.module_id = Some("updated-mod-id".into());
        doc.manifest.module_namespace = Some("updated-ns".into());
        save_workspace(&ws, &doc).unwrap();

        let (_, _, packed) = pack_to_bytes(&ws).unwrap();
        let reparsed = parse_charx_bytes(&packed).unwrap();
        let mod_obj = reparsed.module_json.as_ref().unwrap().get("module").unwrap();
        assert_eq!(mod_obj["id"], json!("updated-mod-id"));
        assert_eq!(mod_obj["namespace"], json!("updated-ns"));

        let drifted = verify_unpacked_roundtrip(&src, &ws).unwrap();
        assert!(!drifted.ok);
        assert!(drifted.drifts.iter().any(|d| d.pointer == "/module_extras/id"));
        assert!(drifted.drifts.iter().any(|d| d.pointer == "/module_extras/namespace"));
    }

    #[test]
    fn pack_to_bytes_is_deterministic_for_charx_and_risum() {
        let stage = tempfile::tempdir().unwrap();
        let json_ws = stage.path().join("json_ws");
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": { "name": "DetBot", "description": "desc", "first_mes": "hi" }
        });
        unpack_bytes_to_dir("json", "det", &serde_json::to_vec(&card).unwrap(), &json_ws).unwrap();
        let (_, _, b1) = pack_to_bytes(&json_ws).unwrap();
        let (_, _, b2) = pack_to_bytes(&json_ws).unwrap();
        assert_eq!(b1, b2);

        let risum_ws = stage.path().join("risum_ws");
        let mod_doc = json!({
            "type": "risuModule",
            "module": {
                "name": "DetMod",
                "description": "d",
                "lorebook": [],
                "regex": [],
                "trigger": [],
                "assets": []
            }
        });
        let raw_risum = build_risum(&mod_doc, &[]).unwrap();
        unpack_bytes_to_dir("risum", "detmod", &raw_risum, &risum_ws).unwrap();
        let (_, _, r1) = pack_to_bytes(&risum_ws).unwrap();
        let (_, _, r2) = pack_to_bytes(&risum_ws).unwrap();
        assert_eq!(r1, r2);
    }

    #[test]
    fn ccv3_lore_preserves_ids_and_custom_extensions_without_default_frontmatter_bloat() {
        let stage = tempfile::tempdir().unwrap();
        let ws = stage.path().join("ccv3_ws");
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "LoreIdBot",
                "description": "desc",
                "first_mes": "hi",
                "character_book": {
                    "entries": [
                        {
                            "id": "550e8400-e29b-41d4-a716-446655440000",
                            "keys": ["castle"],
                            "secondary_keys": [],
                            "comment": "UUID Entry",
                            "content": "Stone walls.",
                            "enabled": true,
                            "insertion_order": 100,
                            "constant": false,
                            "selective": false,
                            "position": "before_char",
                            "use_regex": false,
                            "extensions": {
                                "depth": 0,
                                "selectiveLogic": 0,
                                "addMemo": true,
                                "excludeRecursion": true,
                                "displayIndex": 99,
                                "probability": 100,
                                "useProbability": true,
                                "group": "",
                                "groupOverride": false,
                                "groupWeight": 100,
                                "scanDepth": 3,
                                "caseSensitive": null,
                                "matchWholeWords": null,
                                "useGroupScoring": null,
                                "automationId": "",
                                "role": null,
                                "vectorized": false
                            }
                        },
                        {
                            "id": 42,
                            "keys": ["sword"],
                            "secondary_keys": [],
                            "comment": "Int Entry",
                            "content": "Sharp blade.",
                            "enabled": true,
                            "insertion_order": 100,
                            "constant": false,
                            "selective": false,
                            "position": "before_char",
                            "use_regex": false,
                            "extensions": {
                                "depth": 0,
                                "selectiveLogic": 0,
                                "addMemo": true,
                                "excludeRecursion": false,
                                "probability": 100,
                                "useProbability": true,
                                "group": "",
                                "groupOverride": false,
                                "groupWeight": 100,
                                "scanDepth": null,
                                "caseSensitive": null,
                                "matchWholeWords": null,
                                "useGroupScoring": null,
                                "automationId": "",
                                "role": null,
                                "vectorized": false
                            }
                        },
                        {
                            "id": "0",
                            "keys": ["shield"],
                            "secondary_keys": [],
                            "comment": "NumStr Entry",
                            "content": "Iron shield.",
                            "enabled": true,
                            "insertion_order": 100,
                            "constant": false,
                            "selective": false,
                            "position": "before_char",
                            "use_regex": false
                        }
                    ]
                }
            }
        });
        let raw_json = serde_json::to_vec(&card).unwrap();
        unpack_bytes_to_dir("json", "loreid", &raw_json, &ws).unwrap();

        let doc = load_workspace(&ws).unwrap();
        assert_eq!(doc.lorebook.len(), 3);
        let uuid_ext = doc.lorebook[0]
            .extra
            .get("extensions")
            .and_then(|v| v.as_object())
            .expect("non-default extensions preserved");
        assert_eq!(uuid_ext.len(), 2);
        assert_eq!(uuid_ext.get("excludeRecursion"), Some(&json!(true)));
        assert_eq!(uuid_ext.get("scanDepth"), Some(&json!(3)));
        assert!(
            doc.lorebook[1].extra.is_empty(),
            "default-only CCv3 extensions must not pollute frontmatter extra: {:?}",
            doc.lorebook[1].extra
        );

        let (_, _, packed) = pack_to_bytes(&ws).unwrap();
        let reparsed = parse_charx_bytes(&packed).unwrap();
        let entries = reparsed.card["data"]["character_book"]["entries"]
            .as_array()
            .unwrap();
        assert_eq!(entries[0]["id"], json!("550e8400-e29b-41d4-a716-446655440000"));
        assert_eq!(entries[0]["extensions"]["excludeRecursion"], json!(true));
        assert_eq!(entries[0]["extensions"]["scanDepth"], json!(3));
        assert_eq!(entries[1]["id"], json!(42));
        assert_eq!(entries[2]["id"], json!("0"));

        let mod_entries = reparsed.module_json.unwrap()["module"]["lorebook"]
            .as_array()
            .unwrap()
            .clone();
        assert!(mod_entries[2].get("__uifumi_ccv3_id_str__").is_none());

        let report = verify_archive_bytes_roundtrip("json", "loreid.json", &raw_json).unwrap();
        assert!(report.ok, "drifts: {:?}", report.drifts);
    }

    #[test]
    fn numeric_character_version_and_risup_role2_roundtrip_zero_drift() {
        let stage = tempfile::tempdir().unwrap();
        let card_ws = stage.path().join("num_ver");
        let card = json!({
            "spec": "chara_card_v3",
            "spec_version": "3.0",
            "data": {
                "name": "Kaleido",
                "description": "Desc",
                "first_mes": "Hi",
                "post_history_instructions": "",
                "creator_notes": "",
                "mes_example": "",
                "creator": "Author",
                "character_version": 5,
                "tags": [],
                "alternate_greetings": [],
                "character_book": { "entries": [] },
                "extensions": { "risuai": {} }
            }
        });
        let raw_json = serde_json::to_vec(&card).unwrap();
        unpack_bytes_to_dir("json", "num_ver", &raw_json, &card_ws).unwrap();

        let doc = load_workspace(&card_ws).unwrap();
        assert_eq!(doc.manifest.version, "5");
        let (_, _, packed) = pack_to_bytes(&card_ws).unwrap();
        let reparsed = parse_charx_bytes(&packed).unwrap();
        assert_eq!(reparsed.card["data"]["character_version"], json!(5));
        let card_rep = verify_archive_bytes_roundtrip("json", "num_ver.json", &raw_json).unwrap();
        assert!(card_rep.ok, "card drifts: {:?}", card_rep.drifts);

        let risup_ws = stage.path().join("role2_preset");
        let preset_json = json!({
            "name": "PhemeSample",
            "mainPrompt": "",
            "jailbreak": "",
            "globalNote": "",
            "promptTemplate": [
                {
                    "type": "authornote",
                    "role2": "user",
                    "defaultText": "Stay vivid",
                    "innerFormat": "<an>{{slot}}</an>"
                },
                {
                    "type": "plain",
                    "type2": "globalNote",
                    "role": "user",
                    "text": ""
                }
            ]
        });
        let risup_bytes = build_risup(&RisupArchive {
            preset: preset_json,
            envelope_extras: Map::new(),
            compression_mode: RisupCompressionMode::Gzip,
        })
        .unwrap();
        unpack_bytes_to_dir("risup", "role2_preset", &risup_bytes, &risup_ws).unwrap();
        let pdoc = load_workspace(&risup_ws).unwrap();
        assert_eq!(pdoc.prompts[0].role2.as_deref(), Some("user"));
        assert_eq!(pdoc.prompts[0].default_text.as_deref(), Some("Stay vivid"));
        assert!(
            pdoc.prompts[0].extra.is_empty(),
            "role2 should be promoted out of extra: {:?}",
            pdoc.prompts[0].extra
        );
        let risup_rep =
            verify_archive_bytes_roundtrip("risup", "role2_preset.risup", &risup_bytes).unwrap();
        assert!(risup_rep.ok, "risup drifts: {:?}", risup_rep.drifts);
    }
}
