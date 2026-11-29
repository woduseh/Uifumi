use crate::{
    codec_risum::{build_risum, parse_risum},
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, HashSet},
    io::{Cursor, Read, Write},
    path::Path,
};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const ZIP_LOCAL_HEADER: [u8; 4] = [0x50, 0x4B, 0x03, 0x04];
const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

#[derive(Debug, Clone)]
pub struct CharxAsset {
    pub path: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CharxArchive {
    pub card: Value,
    pub module_json: Option<Value>,
    pub risum_assets: Vec<Vec<u8>>,
    pub assets: Vec<CharxAsset>,
    pub x_meta: BTreeMap<String, Value>,
    pub extra_entries: Vec<CharxAsset>,
}

pub fn normalize_zip_path(raw: &str) -> String {
    raw.replace('\\', "/").trim_start_matches('/').to_string()
}

pub fn is_precompressed_ext(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".webp", ".gif", ".avif", ".mp3", ".ogg", ".opus", ".m4a",
        ".aac", ".flac", ".mp4", ".webm", ".woff", ".woff2",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

pub fn detect_magic_ext(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 4 {
        if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
            return "png";
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return "jpg";
        }
        if bytes.starts_with(b"RIFF") && bytes.len() >= 12 && &bytes[8..12] == b"WEBP" {
            return "webp";
        }
        if bytes.starts_with(b"GIF8") {
            return "gif";
        }
        if bytes.starts_with(b"OggS") {
            return "ogg";
        }
        if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            return "webm";
        }
    }
    "bin"
}

pub fn normalize_regex_type(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "editrequest" => "editprocess".to_string(),
        "edittranslation" => "edittrans".to_string(),
        _ => lower,
    }
}

pub fn normalize_regex_entry(entry: &mut Value) {
    if let Some(obj) = entry.as_object_mut() {
        if let Some(t) = obj.get("type").and_then(|v| v.as_str()) {
            let norm = normalize_regex_type(t);
            obj.insert("type".into(), Value::String(norm));
        }
        let in_val = obj.get("in").cloned().or_else(|| obj.get("find").cloned());
        let out_val = obj
            .get("out")
            .cloned()
            .or_else(|| obj.get("replace").cloned());
        if let Some(v) = in_val {
            obj.insert("in".into(), v);
        }
        if let Some(v) = out_val {
            obj.insert("out".into(), v);
        }
        obj.remove("find");
        obj.remove("replace");
    }
}

pub fn risu_lore_to_ccv3(entry: &Value, index: usize) -> Value {
    let split_csv = |s: &str| -> Vec<Value> {
        s.split(',')
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())
            .map(|k| Value::String(k.to_string()))
            .collect()
    };

    let keys = entry
        .get("key")
        .and_then(|v| v.as_str())
        .map(split_csv)
        .unwrap_or_default();
    let secondary_keys = entry
        .get("secondkey")
        .and_then(|v| v.as_str())
        .map(split_csv)
        .unwrap_or_default();
    let comment = entry
        .get("comment")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let content = entry
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let insert_order = entry
        .get("insertorder")
        .and_then(|v| v.as_i64())
        .unwrap_or(100);
    let always_active = entry
        .get("alwaysActive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let selective = entry
        .get("selective")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let use_regex = entry
        .get("useRegex")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mode = entry.get("mode").and_then(|v| v.as_str()).unwrap_or("normal");
    let depth = entry.get("depth").and_then(|v| v.as_i64()).unwrap_or(0);
    let selective_logic = entry
        .get("selectiveLogic")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let probability = entry
        .get("probability")
        .and_then(|v| v.as_i64())
        .unwrap_or(100);
    let use_probability = entry
        .get("useProbability")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let enabled = entry
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let position = entry
        .get("position")
        .and_then(|v| v.as_str())
        .unwrap_or("before_char");

    let mut ext_map = entry
        .get("extensions")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let defaults = json!({
        "depth": depth,
        "selectiveLogic": selective_logic,
        "addMemo": true,
        "excludeRecursion": false,
        "displayIndex": index,
        "probability": probability,
        "useProbability": use_probability,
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
    });
    if let Some(def_obj) = defaults.as_object() {
        for (k, v) in def_obj {
            ext_map.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    ext_map.insert("depth".into(), json!(depth));
    ext_map.insert("selectiveLogic".into(), json!(selective_logic));
    ext_map.insert("probability".into(), json!(probability));
    ext_map.insert("useProbability".into(), json!(use_probability));

    let mut map = Map::new();
    map.insert("keys".into(), Value::Array(keys));
    map.insert("content".into(), Value::String(content));
    map.insert("extensions".into(), Value::Object(ext_map));
    map.insert("enabled".into(), Value::Bool(enabled));
    map.insert("insertion_order".into(), json!(insert_order));
    map.insert("name".into(), Value::String(comment.clone()));
    map.insert("priority".into(), json!(insert_order));
    map.insert("id".into(), json!(index));
    map.insert("comment".into(), Value::String(comment));
    map.insert("selective".into(), Value::Bool(selective));
    map.insert("secondary_keys".into(), Value::Array(secondary_keys));
    map.insert("constant".into(), Value::Bool(always_active));
    map.insert("position".into(), Value::String(position.to_string()));
    map.insert("use_regex".into(), Value::Bool(use_regex));
    if mode == "folder" {
        map.insert("mode".into(), Value::String("folder".into()));
    }
    if let Some(folder) = entry.get("folder").and_then(|v| v.as_str()) {
        if !folder.is_empty() {
            map.insert("folder".into(), Value::String(folder.to_string()));
        }
    }
    Value::Object(map)
}

pub fn ccv3_lore_to_risu(entry: &Value) -> Value {
    let join_keys = |field: &str| -> String {
        match entry.get(field) {
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    };

    let comment = entry
        .get("comment")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| entry.get("name").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();

    let ext = entry.get("extensions").and_then(|v| v.as_object());

    let mut map = Map::new();
    if let Some(id) = entry.get("id") {
        if let Some(s) = id.as_str() {
            map.insert("id".into(), Value::String(s.to_string()));
        } else if !id.is_null() {
            map.insert("id".into(), Value::String(id.to_string()));
        }
    }
    map.insert("key".into(), Value::String(join_keys("keys")));
    map.insert("secondkey".into(), Value::String(join_keys("secondary_keys")));
    map.insert("comment".into(), Value::String(comment));
    map.insert(
        "content".into(),
        Value::String(
            entry
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        ),
    );
    map.insert(
        "mode".into(),
        Value::String(
            entry
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("normal")
                .to_string(),
        ),
    );
    map.insert(
        "insertorder".into(),
        json!(entry
            .get("insertion_order")
            .and_then(|v| v.as_i64())
            .unwrap_or(100)),
    );
    map.insert(
        "alwaysActive".into(),
        Value::Bool(
            entry
                .get("constant")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        ),
    );
    map.insert(
        "selective".into(),
        Value::Bool(
            entry
                .get("selective")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        ),
    );
    map.insert(
        "useRegex".into(),
        Value::Bool(
            entry
                .get("use_regex")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        ),
    );
    if let Some(pos) = entry.get("position").and_then(|v| v.as_str()) {
        if !pos.is_empty() {
            map.insert("position".into(), Value::String(pos.to_string()));
        }
    }
    if let Some(enabled) = entry.get("enabled").and_then(|v| v.as_bool()) {
        map.insert("enabled".into(), Value::Bool(enabled));
    }
    if let Some(depth) = entry
        .get("depth")
        .or_else(|| ext.and_then(|e| e.get("depth")))
        .and_then(|v| v.as_i64())
    {
        map.insert("depth".into(), json!(depth));
    }
    if let Some(prob) = entry
        .get("probability")
        .or_else(|| ext.and_then(|e| e.get("probability")))
        .and_then(|v| v.as_i64())
    {
        map.insert("probability".into(), json!(prob));
    }
    if let Some(use_prob) = entry
        .get("useProbability")
        .or_else(|| ext.and_then(|e| e.get("useProbability")))
        .and_then(|v| v.as_bool())
    {
        map.insert("useProbability".into(), Value::Bool(use_prob));
    }
    if let Some(sel_logic) = entry
        .get("selectiveLogic")
        .or_else(|| ext.and_then(|e| e.get("selectiveLogic")))
        .and_then(|v| v.as_i64())
    {
        map.insert("selectiveLogic".into(), json!(sel_logic));
    }
    if let Some(folder) = entry.get("folder").and_then(|v| v.as_str()) {
        if !folder.is_empty() {
            map.insert("folder".into(), Value::String(folder.to_string()));
        }
    }
    if let Some(ext_obj) = ext {
        if !ext_obj.is_empty() {
            map.insert("extensions".into(), Value::Object(ext_obj.clone()));
        }
    }
    Value::Object(map)
}

fn find_zip_start(buf: &[u8]) -> usize {
    if buf.starts_with(&ZIP_LOCAL_HEADER) {
        return 0;
    }
    buf.windows(4)
        .position(|w| w == ZIP_LOCAL_HEADER)
        .unwrap_or(0)
}

pub fn parse_charx_bytes(buf: &[u8]) -> Result<CharxArchive> {
    let start = find_zip_start(buf);
    let cursor = Cursor::new(&buf[start..]);
    let mut zip = ZipArchive::new(cursor)?;

    let mut card: Option<Value> = None;
    let mut module_json: Option<Value> = None;
    let mut risum_assets: Vec<Vec<u8>> = Vec::new();
    let mut assets: Vec<CharxAsset> = Vec::new();
    let mut x_meta: BTreeMap<String, Value> = BTreeMap::new();
    let mut extra_entries: Vec<CharxAsset> = Vec::new();

    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx)?;
        if entry.is_dir() {
            continue;
        }
        let name = normalize_zip_path(entry.name());
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;

        if name == "card.json" {
            card = Some(serde_json::from_slice(&data)?);
        } else if name == "module.risum" {
            let parsed = parse_risum(&data)?;
            module_json = Some(parsed.module_json);
            risum_assets = parsed.assets;
        } else if name.starts_with("assets/") {
            assets.push(CharxAsset { path: name, data });
        } else if name.starts_with("x_meta/") && name.ends_with(".json") {
            let meta_key = name
                .trim_start_matches("x_meta/")
                .trim_end_matches(".json")
                .to_string();
            if let Ok(parsed) = serde_json::from_slice::<Value>(&data) {
                x_meta.insert(meta_key, parsed);
            } else {
                extra_entries.push(CharxAsset { path: name, data });
            }
        } else {
            extra_entries.push(CharxAsset { path: name, data });
        }
    }

    let card = card.ok_or_else(|| {
        UifumiError::Format(".charx 아카이브 안에 card.json이 없습니다.".into())
    })?;

    Ok(CharxArchive {
        card,
        module_json,
        risum_assets,
        assets,
        x_meta,
        extra_entries,
    })
}

fn normalize_imported_card(mut raw: Value) -> Result<Value> {
    let Some(obj) = raw.as_object_mut() else {
        return Err(UifumiError::Format(
            "캐릭터 카드 JSON은 객체여야 합니다.".into(),
        ));
    };
    if obj.get("spec").and_then(|v| v.as_str()) == Some("chara_card_v3") {
        return Ok(raw);
    }
    if obj.get("data").and_then(|v| v.as_object()).is_some() {
        obj.insert("spec".into(), Value::String("chara_card_v3".into()));
        obj.insert("spec_version".into(), Value::String("3.0".into()));
        return Ok(raw);
    }
    Ok(json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "data": raw
    }))
}

pub fn parse_png_card(buf: &[u8]) -> Result<CharxArchive> {
    if buf.len() < PNG_MAGIC.len() || !buf.starts_with(&PNG_MAGIC) {
        return Err(UifumiError::Format("유효한 PNG 파일이 아닙니다.".into()));
    }
    let mut chunks = BTreeMap::<String, String>::new();
    let mut offset = PNG_MAGIC.len();
    while offset + 8 <= buf.len() {
        let len = u32::from_be_bytes(buf[offset..offset + 4].try_into().unwrap()) as usize;
        let kind = &buf[offset + 4..offset + 8];
        let data_start = offset + 8;
        let data_end = data_start + len;
        let next = data_end + 4;
        if next > buf.len() {
            break;
        }
        if kind == b"tEXt" {
            let payload = &buf[data_start..data_end];
            if let Some(nul) = payload.iter().position(|&b| b == 0) {
                let key = String::from_utf8_lossy(&payload[..nul]).to_string();
                let val = String::from_utf8_lossy(&payload[nul + 1..]).to_string();
                chunks.insert(key, val);
            }
        }
        offset = next;
    }

    let raw_b64 = chunks
        .get("ccv3")
        .or_else(|| chunks.get("chara"))
        .ok_or_else(|| {
            UifumiError::Format(
                "PNG 파일에서 캐릭터 카드 메타데이터(ccv3/chara)를 찾을 수 없습니다.".into(),
            )
        })?;
    let json_bytes = B64
        .decode(raw_b64.trim())
        .map_err(|e| UifumiError::Format(format!("PNG 카드 Base64 디코드 실패: {e}")))?;
    let card = normalize_imported_card(serde_json::from_slice(&json_bytes)?)?;

    let mut assets = vec![CharxAsset {
        path: "assets/icon/main.png".to_string(),
        data: buf.to_vec(),
    }];
    for (k, v) in chunks {
        if let Some(idx_str) = k.strip_prefix("chara-ext-asset_:") {
            if let Ok(bytes) = B64.decode(v.trim()) {
                let ext = detect_magic_ext(&bytes);
                assets.push(CharxAsset {
                    path: format!("assets/other/png_asset_{idx_str}.{ext}"),
                    data: bytes,
                });
            }
        }
    }

    Ok(CharxArchive {
        card,
        module_json: None,
        risum_assets: Vec::new(),
        assets,
        x_meta: BTreeMap::new(),
        extra_entries: Vec::new(),
    })
}

pub fn parse_json_card(buf: &[u8]) -> Result<CharxArchive> {
    let card = normalize_imported_card(serde_json::from_slice(buf)?)?;
    Ok(CharxArchive {
        card,
        module_json: None,
        risum_assets: Vec::new(),
        assets: Vec::new(),
        x_meta: BTreeMap::new(),
        extra_entries: Vec::new(),
    })
}

pub fn build_charx_bytes(archive: &CharxArchive) -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);

        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

        for extra in &archive.extra_entries {
            let p = normalize_zip_path(&extra.path);
            let opts = if is_precompressed_ext(&p) {
                stored
            } else {
                deflated
            };
            zip.start_file(&p, opts)?;
            zip.write_all(&extra.data)?;
        }

        let mut card = archive.card.clone();
        reconcile_card_assets(&mut card, &archive.assets);
        let card_bytes = serde_json::to_vec_pretty(&card)?;
        zip.start_file("card.json", deflated)?;
        zip.write_all(&card_bytes)?;

        let module_json = archive.module_json.clone().unwrap_or_else(|| {
            let name = card
                .pointer("/data/name")
                .and_then(|v| v.as_str())
                .unwrap_or("Character");
            json!({
                "type": "risuModule",
                "module": {
                    "name": format!("{name} Module"),
                    "description": format!("Module for {name}"),
                    "id": Uuid::new_v4().to_string(),
                    "trigger": [],
                    "regex": [],
                    "lorebook": [],
                    "assets": []
                }
            })
        });
        let risum_bytes = build_risum(&module_json, &archive.risum_assets)?;
        zip.start_file("module.risum", deflated)?;
        zip.write_all(&risum_bytes)?;

        for asset in &archive.assets {
            let p = normalize_zip_path(&asset.path);
            let opts = if is_precompressed_ext(&p) {
                stored
            } else {
                deflated
            };
            zip.start_file(&p, opts)?;
            zip.write_all(&asset.data)?;
        }

        for (meta_name, meta_val) in &archive.x_meta {
            let path = format!("x_meta/{meta_name}.json");
            zip.start_file(path, deflated)?;
            zip.write_all(&serde_json::to_vec(meta_val)?)?;
        }

        zip.finish()?;
    }
    Ok(cursor.into_inner())
}

fn resolve_local_asset_path(uri: &str) -> Option<String> {
    if let Some(rest) = uri.strip_prefix("embeded://") {
        return Some(normalize_zip_path(rest));
    }
    if uri.starts_with("assets/") {
        return Some(normalize_zip_path(uri));
    }
    None
}

fn reconcile_card_assets(card: &mut Value, assets: &[CharxAsset]) {
    let actual_paths: HashSet<String> = assets.iter().map(|a| normalize_zip_path(&a.path)).collect();

    let Some(data) = card.get_mut("data").and_then(|v| v.as_object_mut()) else {
        return;
    };

    let existing_list = data
        .get("assets")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut filtered: Vec<Value> = existing_list
        .into_iter()
        .filter(|entry| {
            let uri = entry.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            match resolve_local_asset_path(uri) {
                Some(local) => actual_paths.contains(&local),
                None => true,
            }
        })
        .collect();

    let covered_paths: HashSet<String> = filtered
        .iter()
        .filter_map(|e| e.get("uri").and_then(|v| v.as_str()))
        .filter_map(resolve_local_asset_path)
        .collect();

    let mut has_main_icon = filtered.iter().any(|e| {
        e.get("type").and_then(|v| v.as_str()) == Some("icon")
            && e.get("name").and_then(|v| v.as_str()) == Some("main")
    });

    for asset in assets {
        let norm = normalize_zip_path(&asset.path);
        if covered_paths.contains(&norm) {
            continue;
        }
        let path_obj = Path::new(&norm);
        let ext = path_obj
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let stem = path_obj
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("asset")
            .to_string();
        let is_icon = norm.starts_with("assets/icon/");
        let is_primary = is_icon && !has_main_icon;
        if is_primary {
            has_main_icon = true;
        }
        filtered.push(json!({
            "type": if is_icon { "icon" } else { "x-risu-asset" },
            "uri": format!("embeded://{norm}"),
            "name": if is_primary { "main".to_string() } else { stem },
            "ext": ext
        }));
    }

    data.insert("assets".into(), Value::Array(filtered));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charx_roundtrip() {
        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "우이",
                    "description": "고서관의 마술사",
                    "first_mes": "책 좀 조용히 다뤄주세요...",
                    "character_book": { "entries": [] },
                    "extensions": { "risuai": {} }
                }
            }),
            module_json: None,
            risum_assets: vec![],
            assets: vec![CharxAsset {
                path: "assets/icon/main.png".into(),
                data: vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
            }],
            x_meta: BTreeMap::new(),
            extra_entries: vec![],
        };
        let bytes = build_charx_bytes(&archive).unwrap();
        let parsed = parse_charx_bytes(&bytes).unwrap();
        assert_eq!(parsed.card["data"]["name"], "우이");
        assert_eq!(parsed.assets.len(), 1);
        assert_eq!(parsed.assets[0].path, "assets/icon/main.png");
    }
}
