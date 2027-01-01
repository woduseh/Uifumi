use crate::{
    archive_io::{ArchiveFile, Extraction},
    codec_risum::{parse_risum, write_risum_bytes},
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    borrow::Borrow,
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, Cursor, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const PNG_MAGIC: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
pub(crate) const PNG_MISSING_CARD: &str =
    "PNG 파일에서 캐릭터 카드 메타데이터(ccv3/chara)를 찾을 수 없습니다.";
const MAX_CHARX_ENTRIES: usize = 65_536;
const MAX_CHARX_JSON_BYTES: usize = 64 * 1024 * 1024;
const MAX_CHARX_RISUM_BYTES: usize = 256 * 1024 * 1024;
const MAX_CHARX_ASSET_BYTES: usize = 256 * 1024 * 1024;
const MAX_CHARX_TOTAL_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_PREALLOC_BYTES: u64 = 1024 * 1024;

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

fn is_windows_reserved_name(segment: &str) -> bool {
    let base = segment.split('.').next().unwrap_or(segment);
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn sanitize_ext(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 16
        || !trimmed.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(trimmed)
}

pub fn sanitize_rel_path(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.contains('\\') || raw.contains('\0') {
        return Err(UifumiError::Format(format!(
            "유효하지 않은 상대 경로입니다: {raw}"
        )));
    }
    if raw.starts_with('/') {
        return Err(UifumiError::Format(format!(
            "절대 경로는 허용되지 않습니다: {raw}"
        )));
    }
    let mut parts = Vec::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| UifumiError::Format(format!("유효하지 않은 경로 문자입니다: {raw}")))?;
                if s.contains(':')
                    || s.bytes()
                        .any(|b| b < 0x20 || matches!(b, b'<' | b'>' | b'"' | b'|' | b'?' | b'*'))
                    || s.ends_with('.')
                    || s.ends_with(' ')
                    || is_windows_reserved_name(s)
                {
                    return Err(UifumiError::Format(format!(
                        "허용되지 않은 경로 구성 요소입니다: {raw}"
                    )));
                }
                parts.push(s);
            }
            Component::CurDir | Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(UifumiError::Format(format!(
                    "상위/루트 경로 이동은 허용되지 않습니다: {raw}"
                )));
            }
        }
    }
    if parts.is_empty() {
        return Err(UifumiError::Format(format!(
            "빈 상대 경로는 허용되지 않습니다: {raw}"
        )));
    }
    Ok(parts.join("/"))
}

fn read_entry_bounded<R: Read>(
    reader: R,
    max_bytes: usize,
    size_hint: u64,
    label: &str,
) -> Result<Vec<u8>> {
    let cap = size_hint.min(MAX_PREALLOC_BYTES).min(max_bytes as u64) as usize;
    let mut data = Vec::with_capacity(cap);
    let limit = (max_bytes as u64).saturating_add(1);
    reader.take(limit).read_to_end(&mut data)?;
    if data.len() > max_bytes {
        return Err(UifumiError::Format(format!(
            "아카이브 항목 크기가 허용 한도({} MiB)를 초과합니다: {label}",
            max_bytes / (1024 * 1024)
        )));
    }
    Ok(data)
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

pub fn deterministic_module_id(seed_name: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"uifumi:charx:module:");
    hasher.update(seed_name.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes).to_string()
}

fn is_default_ccv3_lore_extension(key: &str, val: &Value) -> bool {
    match (key, val) {
        (
            "depth" | "selectiveLogic" | "probability" | "useProbability" | "displayIndex",
            _,
        ) => true,
        ("addMemo", Value::Bool(true)) => true,
        ("excludeRecursion" | "groupOverride" | "vectorized", Value::Bool(false)) => true,
        ("group" | "automationId", Value::String(s)) if s.is_empty() => true,
        ("groupWeight", Value::Number(n)) if n.as_i64() == Some(100) => true,
        (
            "scanDepth" | "caseSensitive" | "matchWholeWords" | "useGroupScoring" | "role",
            Value::Null,
        ) => true,
        _ => false,
    }
}

pub fn risu_lore_to_ccv3(entry: &Value, index: usize) -> Value {
    let force_str_id = entry
        .get("__uifumi_ccv3_id_str__")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    risu_lore_to_ccv3_with_id_hint(entry, index, force_str_id)
}

pub fn risu_lore_to_ccv3_with_id_hint(
    entry: &Value,
    index: usize,
    force_str_id: bool,
) -> Value {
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
    let id_val = match entry.get("id").and_then(|v| v.as_str()) {
        Some(s) if !s.is_empty() && !s.starts_with("lore_") => {
            if force_str_id {
                Value::String(s.to_string())
            } else if let Ok(n) = s.parse::<i64>() {
                json!(n)
            } else {
                Value::String(s.to_string())
            }
        }
        _ => json!(index),
    };
    map.insert("id".into(), id_val);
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
            if s.parse::<i64>().is_ok() {
                map.insert("__uifumi_ccv3_id_str__".into(), Value::Bool(true));
            }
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
        let mut custom_ext = Map::new();
        for (k, v) in ext_obj {
            if !is_default_ccv3_lore_extension(k, v) {
                custom_ext.insert(k.clone(), v.clone());
            }
        }
        if !custom_ext.is_empty() {
            map.insert("extensions".into(), Value::Object(custom_ext));
        }
    }
    Value::Object(map)
}

fn unique_asset_path(name: &str, seen: &mut HashSet<String>) -> Result<String> {
    let safe = sanitize_rel_path(name)?;
    if !safe.starts_with("assets/") {
        return Err(UifumiError::Format(format!("허용되지 않은 에셋 경로입니다: {safe}")));
    }
    if !seen.insert(safe.to_lowercase()) {
        return Err(UifumiError::Format(format!("대소문자를 구분하지 않는 에셋 경로 충돌: {safe}")));
    }
    Ok(safe)
}

// Polyglot cards can have an image prefix. Keep the ZIP reader's offsets
// relative to its first local header: otherwise an embedded ZIP signature in
// the last asset may be mistaken for the actual central directory.
#[derive(Clone)]
struct ZipPayload<R> {
    reader: R,
    start: u64,
}

impl<R: Read> Read for ZipPayload<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl<R: Seek> Seek for ZipPayload<R> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid ZIP offset");
        let absolute = match pos {
            SeekFrom::Start(n) => SeekFrom::Start(self.start.checked_add(n).ok_or_else(invalid)?),
            other => other,
        };
        self.reader
            .seek(absolute)?
            .checked_sub(self.start)
            .ok_or_else(invalid)
    }
}

fn open_charx<R: Read + Seek>(mut reader: R) -> Result<ZipArchive<ZipPayload<R>>> {
    const HEADER: &[u8; 4] = b"PK\x03\x04";
    let mut head = [0; 4];
    let mut start = 0;
    if reader.read(&mut head)? != 4 || &head != HEADER {
        reader.rewind()?;
        let mut buffer = vec![0; 64 * 1024];
        let mut carry = 0;
        let mut offset = 0;
        loop {
            let read = reader.read(&mut buffer[carry..])?;
            if read == 0 {
                break;
            }
            let end = carry + read;
            if let Some(i) = buffer[..end].windows(4).position(|w| w == HEADER) {
                start = offset + i as u64;
                break;
            }
            carry = end.min(3);
            buffer.copy_within(end - carry..end, 0);
            offset += (end - carry) as u64;
        }
    }
    reader.seek(SeekFrom::Start(start))?;
    Ok(ZipArchive::new(ZipPayload { reader, start })?)
}

pub fn parse_charx_bytes(buf: &[u8]) -> Result<CharxArchive> {
    let mut zip = open_charx(Cursor::new(buf))?;
    let index = read_charx_index(&mut zip)?;
    let mut assets = Vec::with_capacity(index.assets.len());
    for (idx, path) in index.assets {
        let entry = zip.by_index(idx)?;
        let hint = entry.size();
        let data = read_entry_bounded(entry, MAX_CHARX_ASSET_BYTES, hint, &path)?;
        count_extracted(&index.total, data.len())?;
        assets.push(CharxAsset { path, data });
    }
    Ok(CharxArchive {
        card: index.meta.card,
        module_json: index.meta.module_json,
        risum_assets: index.meta.risum_assets,
        assets,
        x_meta: index.meta.x_meta,
        extra_entries: index.meta.extra_entries,
    })
}

pub(crate) fn reject_chat_export(card: &Value) -> Result<()> {
    fn chat_type(value: &Value) -> Option<&str> {
        value
            .get("type")?
            .as_str()
            .filter(|kind| matches!(*kind, "risuChat" | "risuAllChats"))
    }

    // Uimori identifies exports by type before checking the version. Older Uifumi
    // kept object payloads at the root but wrapped array exports as flat cards.
    let legacy_export = || {
        let data = card.get("data")?;
        let kind = chat_type(data)?;
        let chats = data.get("data")?.as_array()?;
        // Unlike a root discriminator, data.type may be a custom card field.
        let is_export = data["ver"].is_number()
            || chats
                .iter()
                .any(|c| c["message"].is_array() || c["note"].is_string());
        is_export.then_some(kind)
    };
    if let Some(kind) = chat_type(card).or_else(legacy_export) {
        return Err(UifumiError::Format(format!(
            "RisuAI 채팅 기록({kind})은 캐릭터 카드로 열거나 제본할 수 없습니다. 우이모리에서 대상 봇 메뉴의 ‘RisuAI 채팅 가져오기’를 선택하고 원본 JSON을 불러오세요."
        )));
    }
    Ok(())
}

// Studio inspects drops before closing a workspace or importing a plain image.
// A dry run reads the same metadata without decoding embedded PNG assets.
pub(crate) fn preflight_card_file(path: &Path) -> Result<bool> {
    let Some(ext) = path.extension() else {
        return Ok(false);
    };
    if ext.eq_ignore_ascii_case("json") {
        parse_json_card(&fs::read(path)?)?;
        return Ok(true);
    }
    if ext.eq_ignore_ascii_case("png") {
        return Ok(png_card_metadata(&fs::read(path)?)?.is_some());
    }
    Ok(false)
}

fn normalize_imported_card(mut raw: Value) -> Result<Value> {
    reject_chat_export(&raw)?;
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

fn png_text_chunks(buf: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut remaining = buf.strip_prefix(&PNG_MAGIC).unwrap_or_default();
    std::iter::from_fn(move || loop {
        let len = u32::from_be_bytes(remaining.get(..4)?.try_into().ok()?) as usize;
        let kind = remaining.get(4..8)?;
        let end = 8usize.checked_add(len)?;
        let payload = remaining.get(8..end)?;
        remaining = remaining.get(end.checked_add(4)?..)?;
        if kind == b"tEXt" {
            if let Some(nul) = payload.iter().position(|&b| b == 0) {
                return Some((&payload[..nul], &payload[nul + 1..]));
            }
        }
    })
}

pub fn has_png_card_chunk(buf: &[u8]) -> bool {
    png_text_chunks(buf).any(|(key, _)| matches!(key, b"ccv3" | b"chara"))
}

fn png_card_metadata(buf: &[u8]) -> Result<Option<Value>> {
    let (mut ccv3, mut chara, mut persona) = (None, None, None);
    for (key, value) in png_text_chunks(buf) {
        match key {
            b"ccv3" => ccv3 = Some(value),
            b"chara" => chara = Some(value),
            b"persona" => persona = Some(value),
            _ => {}
        }
    }
    let Some(raw_b64) = ccv3.or(chara) else {
        // The user persona export has its own schema. An unrelated tEXt key
        // must not prevent an ordinary image from being used as an asset.
        if persona
            .and_then(|encoded| B64.decode(encoded.trim_ascii()).ok())
            .and_then(|json| serde_json::from_slice::<Value>(&json).ok())
            .is_some_and(|p| p["name"].is_string() && p["personaPrompt"].is_string())
        {
            return Err(UifumiError::Format(
                "RisuAI 사용자 페르소나 전용 PNG(persona)는 Uifumi에서 지원하지 않습니다. RisuAI의 사용자 페르소나 가져오기나 Uimori v1.6.1+ 서재 가져오기를 이용하세요. --kind persona는 캐릭터 카드를 페르소나 역할로 등록하는 옵션입니다.".into(),
            ));
        }
        return Ok(None);
    };
    let json_bytes = B64
        .decode(String::from_utf8_lossy(raw_b64).trim())
        .map_err(|e| UifumiError::Format(format!("PNG 카드 Base64 디코드 실패: {e}")))?;
    normalize_imported_card(serde_json::from_slice(&json_bytes)?).map(Some)
}

pub fn parse_png_card(buf: &[u8]) -> Result<CharxArchive> {
    if !buf.starts_with(&PNG_MAGIC) {
        return Err(UifumiError::Format("유효한 PNG 파일이 아닙니다.".into()));
    }
    let mut card = png_card_metadata(buf)?
        .ok_or_else(|| UifumiError::Format(PNG_MISSING_CARD.into()))?;
    let chunks: BTreeMap<_, _> = png_text_chunks(buf)
        .filter(|(k, _)| k.starts_with(b"chara-ext-asset_"))
        .map(|(k, v)| (String::from_utf8_lossy(k), String::from_utf8_lossy(v)))
        .collect();

    let mut assets = vec![CharxAsset {
        path: "assets/icon/main.png".to_string(),
        data: buf.to_vec(),
    }];
    // RisuAI characterCards.ts stores PNG image references as ccdefault: and __asset:<index>.
    let mut references = HashMap::from([("ccdefault:".to_owned(), 0)]);
    for (k, v) in chunks {
        if let Some(index) = k.strip_prefix("chara-ext-asset_") {
            let index = index.strip_prefix(':').unwrap_or(index);
            let bytes = B64.decode(v.trim()).map_err(|e| {
                UifumiError::Format(format!("PNG 에셋 {index} Base64 디코드 실패: {e}"))
            })?;
            let ext = detect_magic_ext(&bytes);
            references.insert(format!("__asset:{index}"), assets.len());
            assets.push(CharxAsset {
                path: sanitize_rel_path(&format!("assets/other/png_asset_{index}.{ext}"))?,
                data: bytes,
            });
        }
    }
    if let Some(entries) = card.pointer_mut("/data/assets").and_then(Value::as_array_mut) {
        for entry in entries {
            if let Some(&index) = entry["uri"].as_str().and_then(|uri| references.get(uri)) {
                entry["uri"] = Value::String(format!("embeded://{}", assets[index].path));
            }
        }
    }
    reconcile_card_assets(&mut card, &assets);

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
    let mut out = Cursor::new(Vec::new());
    write_charx(
        archive.card.clone(),
        archive.module_json.as_ref(),
        archive.risum_assets.iter().map(Ok),
        &archive.x_meta,
        archive.extra_entries.iter().map(Ok),
        archive
            .assets
            .iter()
            .map(|a| (a.path.as_str(), AssetPayload::Bytes(&a.data))),
        &mut out,
    )?;
    Ok(out.into_inner())
}

pub struct StreamedCharxMeta {
    pub card: Value,
    pub module_json: Option<Value>,
    pub risum_assets: Vec<Vec<u8>>,
    pub x_meta: BTreeMap<String, Value>,
    pub extra_entries: Vec<CharxAsset>,
    pub asset_hashes: BTreeMap<String, String>,
}

struct CharxIndex {
    meta: StreamedCharxMeta,
    assets: Vec<(usize, String)>,
    total: AtomicU64,
}

fn count_extracted(total: &AtomicU64, len: usize) -> Result<()> {
    let previous = total.fetch_add(len as u64, Ordering::Relaxed);
    if previous.saturating_add(len as u64) > MAX_CHARX_TOTAL_BYTES {
        return Err(UifumiError::Format(
            ".charx 압축 해제 총 크기가 허용 한도를 초과합니다.".into(),
        ));
    }
    Ok(())
}

fn read_charx_index<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Result<CharxIndex> {
    if zip.len() > MAX_CHARX_ENTRIES {
        return Err(UifumiError::Format(format!(
            ".charx 아카이브 항목 수({})가 허용 한도({MAX_CHARX_ENTRIES})를 초과합니다.",
            zip.len()
        )));
    }

    let mut card: Option<Value> = None;
    let mut module_json: Option<Value> = None;
    let mut risum_assets: Vec<Vec<u8>> = Vec::new();
    let mut x_meta: BTreeMap<String, Value> = BTreeMap::new();
    let mut extra_entries: Vec<CharxAsset> = Vec::new();
    let mut asset_jobs: Vec<(usize, String)> = Vec::new();
    let mut seen_assets = HashSet::new();
    let total_extracted = AtomicU64::new(0);

    for idx in 0..zip.len() {
        // Validate all asset paths before extracting anything. Only open each
        // payload when it is actually read, not while scanning the directory.
        let name = normalize_zip_path(zip.name_for_index(idx).expect("valid ZIP index"));
        if name.ends_with('/') {
            continue;
        }
        if name.starts_with("assets/") {
            let safe = unique_asset_path(&name, &mut seen_assets)?;
            asset_jobs.push((idx, safe));
            continue;
        }

        let entry_limit = if name == "module.risum" {
            MAX_CHARX_RISUM_BYTES
        } else {
            MAX_CHARX_JSON_BYTES
        };
        let entry = zip.by_index(idx)?;
        let hint = entry.size();
        let data = read_entry_bounded(entry, entry_limit, hint, &name)?;
        count_extracted(&total_extracted, data.len())?;

        if name == "card.json" {
            let parsed = serde_json::from_slice(&data)?;
            reject_chat_export(&parsed)?;
            card = Some(parsed);
        } else if name == "module.risum" {
            let parsed = parse_risum(&data)?;
            module_json = Some(parsed.module_json);
            risum_assets = parsed.assets;
        } else if name.starts_with("x_meta/") && name.ends_with(".json") {
            let safe = sanitize_rel_path(&name)?;
            let meta_key = safe
                .trim_start_matches("x_meta/")
                .trim_end_matches(".json")
                .to_string();
            if let Ok(parsed) = serde_json::from_slice::<Value>(&data) {
                x_meta.insert(meta_key, parsed);
            } else {
                extra_entries.push(CharxAsset { path: safe, data });
            }
        } else if let Ok(safe) = sanitize_rel_path(&name) {
            extra_entries.push(CharxAsset { path: safe, data });
        }
    }

    let card = card.ok_or_else(|| {
        UifumiError::Format(".charx 아카이브 안에 card.json이 없습니다.".into())
    })?;

    Ok(CharxIndex {
        meta: StreamedCharxMeta {
            card,
            module_json,
            risum_assets,
            x_meta,
            extra_entries,
            asset_hashes: BTreeMap::new(),
        },
        assets: asset_jobs,
        total: total_extracted,
    })
}

fn hash_charx_asset(
    mut reader: impl Read,
    mut writer: impl Write,
    name: &str,
    total: &AtomicU64,
) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n;
        if size > MAX_CHARX_ASSET_BYTES {
            return Err(UifumiError::Format(format!(
                "아카이브 항목 크기가 허용 한도({} MiB)를 초과합니다: {name}",
                MAX_CHARX_ASSET_BYTES / (1024 * 1024)
            )));
        }
        count_extracted(total, n)?;
        hasher.update(&buf[..n]);
        writer.write_all(&buf[..n])?;
    }
    writer.flush()?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub(crate) fn inspect_charx_stream(reader: impl Read + Seek) -> Result<StreamedCharxMeta> {
    let mut zip = open_charx(reader)?;
    let CharxIndex {
        mut meta,
        assets,
        total,
    } = read_charx_index(&mut zip)?;
    for (idx, rel) in assets {
        let hash = hash_charx_asset(zip.by_index(idx)?, std::io::sink(), &rel, &total)?;
        meta.asset_hashes.insert(rel, hash);
    }
    Ok(meta)
}

pub fn extract_charx_file_streaming(
    src_path: &Path,
    target_dir: &Path,
) -> Result<StreamedCharxMeta> {
    let source = ArchiveFile::open(src_path)?;
    extract_charx_stream(source.cursor(), Extraction::Workspace(target_dir))
}

pub(crate) fn extract_charx_stream<R: Read + Seek + Clone + Send>(
    reader: R,
    target: Extraction<'_>,
) -> Result<StreamedCharxMeta> {
    let mut zip = open_charx(reader)?;
    let CharxIndex {
        mut meta,
        assets,
        total,
    } = read_charx_index(&mut zip)?;
    let mut parents = HashSet::new();
    for (_, rel) in &assets {
        if let Some(parent) = Path::new(rel).parent() {
            parents.insert(parent);
        }
    }
    for parent in parents {
        fs::create_dir_all(target.path().join(parent))?;
    }

    // ZipArchive clones share the parsed central directory and use independent cursors.
    let next = AtomicUsize::new(0);
    let extract = |mut archive: ZipArchive<ZipPayload<R>>| -> Result<Vec<(String, String)>> {
        let mut results = Vec::new();
        while let Some((idx, path)) = assets.get(next.fetch_add(1, Ordering::Relaxed)) {
            let entry = archive.by_index(*idx)?;
            let hash =
                target.write_asset(path, |out| hash_charx_asset(entry, out, path, &total))?;
            results.push((path.clone(), hash));
        }
        Ok(results)
    };
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(8)
        .min(assets.len());
    std::thread::scope(|scope| -> Result<()> {
        let mut handles = Vec::new();
        for _ in 1..workers {
            let local = zip.clone();
            let work = &extract;
            handles.push(scope.spawn(move || work(local)));
        }
        meta.asset_hashes.extend(extract(zip)?);
        for handle in handles {
            meta.asset_hashes
                .extend(handle.join().expect("CHARX extraction worker panicked")?);
        }
        Ok(())
    })?;
    Ok(meta)
}

pub fn build_charx_streaming_to_writer<W: Write + Seek>(
    card: &Value,
    module_json: Option<&Value>,
    risum_assets: &[Vec<u8>],
    x_meta: &BTreeMap<String, Value>,
    extra_entries: &[CharxAsset],
    asset_files: &[(String, PathBuf)],
    writer: W,
) -> Result<()> {
    write_charx(
        card.clone(),
        module_json,
        risum_assets.iter().map(Ok),
        x_meta,
        extra_entries.iter().map(Ok),
        asset_files
            .iter()
            .map(|(name, file)| (name.as_str(), AssetPayload::File(file))),
        writer,
    )
}

#[derive(Clone, Copy)]
pub(crate) enum AssetPayload<'a> {
    Bytes(&'a [u8]),
    File(&'a Path),
}

pub(crate) fn write_charx<'a>(
    mut card: Value,
    module_json: Option<&Value>,
    risum_assets: impl IntoIterator<Item = Result<impl AsRef<[u8]>>>,
    x_meta: &BTreeMap<String, Value>,
    extra_entries: impl IntoIterator<Item = Result<impl Borrow<CharxAsset>>>,
    assets: impl Iterator<Item = (&'a str, AssetPayload<'a>)> + Clone,
    writer: impl Write + Seek,
) -> Result<()> {
    reject_chat_export(&card)?;
    let mut zip = ZipWriter::new(writer);
    let deflated = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    let stored = deflated.compression_method(CompressionMethod::Stored);
    let options = |path: &str| {
        if is_precompressed_ext(path) {
            stored
        } else {
            deflated
        }
    };

    for extra in extra_entries {
        let extra = extra?;
        let extra = extra.borrow();
        let path = normalize_zip_path(&extra.path);
        zip.start_file(&path, options(&path))?;
        zip.write_all(&extra.data)?;
    }

    reconcile_card_asset_paths(&mut card, assets.clone().map(|(path, _)| path));
    zip.start_file("card.json", deflated)?;
    zip.write_all(&serde_json::to_vec_pretty(&card)?)?;

    let default_module;
    let module = if let Some(module) = module_json {
        module
    } else {
        let name = card
            .pointer("/data/name")
            .and_then(Value::as_str)
            .unwrap_or("Character");
        default_module = json!({
            "type": "risuModule",
            "module": {
                "name": format!("{name} Module"),
                "description": format!("Module for {name}"),
                "id": deterministic_module_id(name),
                "trigger": [], "regex": [], "lorebook": [], "assets": []
            }
        });
        &default_module
    };
    zip.start_file("module.risum", deflated)?;
    write_risum_bytes(module, risum_assets, &mut zip)?;

    let mut buf = [0; 64 * 1024];
    for (name, asset) in assets {
        let path = normalize_zip_path(name);
        zip.start_file(&path, options(&path))?;
        match asset {
            AssetPayload::Bytes(bytes) => zip.write_all(bytes)?,
            AssetPayload::File(file) => {
                let mut src = File::open(file)?;
                loop {
                    let n = src.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    zip.write_all(&buf[..n])?;
                }
            }
        }
    }

    for (key, value) in x_meta {
        zip.start_file(format!("x_meta/{key}.json"), deflated)?;
        zip.write_all(&serde_json::to_vec(value)?)?;
    }
    zip.finish()?;
    Ok(())
}

pub(crate) fn resolve_local_asset_path(uri: &str) -> Option<String> {
    let local = match uri.split_once("://") {
        Some((scheme, rest))
            if scheme.eq_ignore_ascii_case("embeded") || scheme.eq_ignore_ascii_case("embedded") =>
        {
            rest
        }
        None if uri.starts_with("assets/") => uri,
        _ => return None,
    };
    Some(normalize_zip_path(local))
}

pub(crate) fn update_asset_bindings(card: &mut Value, old_path: &str, new_path: Option<&str>) -> bool {
    let Some(entries) = card.pointer_mut("/data/assets").and_then(Value::as_array_mut) else {
        return false;
    };
    if new_path == Some(old_path) {
        return false;
    }
    let old = Path::new(old_path);
    let mut updated = false;
    entries.retain_mut(|entry| {
        let Some(uri) = entry.get("uri").and_then(Value::as_str) else {
            return true;
        };
        if resolve_local_asset_path(uri).as_deref() != Some(old_path) {
            return true;
        }
        updated = true;
        let Some(new_path) = new_path else {
            return false;
        };
        let new = Path::new(new_path);
        entry["uri"] = Value::String(match uri.split_once("://") {
            Some((scheme, _)) => format!("{scheme}://{new_path}"),
            None => new_path.to_string(),
        });
        if old.extension() != new.extension() {
            entry["ext"] = json!(new.extension().and_then(|ext| ext.to_str()).unwrap_or(""));
        }
        let main_icon = entry["type"] == "icon" && entry["name"] == "main";
        if let Some(name) = entry.get("name").and_then(Value::as_str).filter(|_| !main_icon) {
            // Only aliases derived from the old filename follow the file on rename.
            if Some(name) == old.file_stem().and_then(|s| s.to_str()) {
                entry["name"] = json!(new.file_stem().and_then(|s| s.to_str()));
            } else if Some(name) == old.file_name().and_then(|s| s.to_str()) {
                entry["name"] = json!(new.file_name().and_then(|s| s.to_str()));
            }
        }
        true
    });
    updated
}

pub(crate) fn reconcile_card_assets(card: &mut Value, assets: &[CharxAsset]) {
    reconcile_card_asset_paths(card, assets.iter().map(|a| a.path.as_str()));
}

pub(crate) fn reconcile_card_asset_paths<'a>(
    card: &mut Value,
    paths: impl Iterator<Item = &'a str> + Clone,
) {
    let actual_paths: HashSet<String> = paths.clone().map(normalize_zip_path).collect();

    let Some(data) = card.get_mut("data").and_then(|v| v.as_object_mut()) else {
        return;
    };

    let mut filtered = match data.remove("assets") {
        Some(Value::Array(rows)) => rows,
        _ => Vec::new(),
    };
    filtered.retain(|entry| {
        let uri = entry.get("uri").and_then(Value::as_str).unwrap_or("");
        match resolve_local_asset_path(uri) {
            Some(local) if local.starts_with("assets/") => actual_paths.contains(&local),
            _ => true,
        }
    });

    let covered_paths: HashSet<String> = filtered
        .iter()
        .filter_map(|e| e.get("uri").and_then(|v| v.as_str()))
        .filter_map(resolve_local_asset_path)
        .collect();

    let mut has_main_icon = filtered.iter().any(|e| {
        e.get("type").and_then(|v| v.as_str()) == Some("icon")
            && e.get("name").and_then(|v| v.as_str()) == Some("main")
    });

    for path in paths {
        let norm = normalize_zip_path(path);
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

    fn make_png_text_chunk(key: &str, value: &str) -> Vec<u8> {
        let mut payload = Vec::with_capacity(key.len() + 1 + value.len());
        payload.extend_from_slice(key.as_bytes());
        payload.push(0);
        payload.extend_from_slice(value.as_bytes());

        let mut chunk = Vec::with_capacity(12 + payload.len());
        chunk.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        chunk.extend_from_slice(b"tEXt");
        chunk.extend_from_slice(&payload);
        chunk.extend_from_slice(&[0u8; 4]);
        chunk
    }

    #[test]
    fn chat_exports_are_not_cards_regardless_of_version_or_container() {
        let chat = json!({
            "name": "Synthetic", "message": [{"role": "user", "data": "private-text"}],
            "note": "private-note", "localLore": []
        });
        for kind in ["risuChat", "risuAllChats"] {
            for ver in [1, 2, 99] {
                let mut export = json!({"type": kind, "ver": ver, "data": chat});
                if kind == "risuAllChats" {
                    export["data"] = json!([chat]);
                }
                if ver == 2 {
                    export["folders"] = json!([]);
                }
                let bytes = serde_json::to_vec(&export).unwrap();
                let mut png = PNG_MAGIC.to_vec();
                png.extend(make_png_text_chunk("chara", &B64.encode(&bytes)));
                for result in [parse_json_card(&bytes), parse_png_card(&png)] {
                    let err = result.unwrap_err().to_string();
                    assert!(err.contains(kind) && err.contains("RisuAI 채팅 가져오기"));
                    assert!(!err.contains("private-"));
                }
            }
        }
    }

    #[test]
    fn user_persona_png_is_distinct_from_a_card_or_an_ordinary_image() {
        let mut png = PNG_MAGIC.to_vec();
        png.extend(make_png_text_chunk("persona", "unrelated"));
        assert!(png_card_metadata(&png).unwrap().is_none());
        let persona =
            json!({"name":"Synthetic","personaPrompt":"private-prompt","note":"private-note"});
        png.extend(make_png_text_chunk(
            "persona",
            &B64.encode(persona.to_string()),
        ));
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("persona.PNG");
        fs::write(&path, &png).unwrap();
        let drop_error = crate::session::StudioSession::new()
            .dispatch_with_meta("inspect_dropped_path", json!({"path": path}))
            .unwrap_err();
        for error in [drop_error, parse_png_card(&png).unwrap_err().to_string()] {
            assert!(error.contains("사용자 페르소나 전용 PNG"));
            assert!(error.contains("--kind persona"));
            assert!(!error.contains("private-"));
        }
        let card = json!({"name":"Card","extensions":{"example":{"personaPrompt":"custom"}}});
        png.extend(make_png_text_chunk("chara", &B64.encode(card.to_string())));
        assert_eq!(parse_png_card(&png).unwrap().card["data"]["name"], "Card");
    }

    #[test]
    fn png_embedded_references_become_charx_paths_without_renaming_aliases() {
        let card = json!({
            "spec": "chara_card_v3", "spec_version": "3.0",
            "data": {
                "name": "Test", "description": "", "first_mes": "{{img::smile}}",
                "assets": [
                    {"type":"icon", "name":"main", "ext":"png", "uri":"ccdefault:"},
                    {"type":"emotion", "name":"smile", "ext":"gif", "uri":"__asset:9"}
                ]
            }
        });
        let mut png = PNG_MAGIC.to_vec();
        png.extend(make_png_text_chunk("ccv3", &B64.encode(card.to_string())));
        png.extend(make_png_text_chunk("chara-ext-asset_:9", &B64.encode(b"GIF89a")));
        let archive = parse_png_card(&png).unwrap();
        let packed = parse_charx_bytes(&build_charx_bytes(&archive).unwrap()).unwrap();
        let entries = packed.card["data"]["assets"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["uri"], "embeded://assets/icon/main.png");
        assert_eq!(entries[1]["uri"], "embeded://assets/other/png_asset_9.gif");
        assert_eq!(entries[1]["name"], "smile");
        assert_eq!(entries[1]["type"], "emotion");
    }

    #[test]
    fn updates_bindings_for_local_aliases_without_changing_main_icon_or_remote_entries() {
        let mut card = json!({"data":{"assets":[
            {"type":"icon", "name":"main", "uri":"embeded://assets/icon/main.png"},
            {"type":"emotion", "name":"main.png", "uri":"embedded://assets/icon/main.png"},
            {"type":"emotion", "name":"main", "uri":"assets/icon/main.png"},
            {"type":"emotion", "name":"smile", "uri":"assets/icon/main.png", "ext":"png"},
            {"type":"emotion", "name":"smile", "uri":"https://example.com/main.png"}
        ]}});
        assert!(update_asset_bindings(
            &mut card, "assets/icon/main.png", Some("assets/icon/portrait.webp"),
        ));
        let entries = &card["data"]["assets"];
        assert_eq!(entries[0]["name"], "main");
        assert_eq!(entries[1]["name"], "portrait.webp");
        assert_eq!(entries[1]["uri"], "embedded://assets/icon/portrait.webp");
        assert_eq!(entries[2]["name"], "portrait");
        assert_eq!(entries[3]["name"], "smile");
        assert_eq!(entries[3]["ext"], "webp");
        assert!(!update_asset_bindings(&mut card, "assets/icon/main.png", None));
        assert!(update_asset_bindings(&mut card, "assets/icon/portrait.webp", None));
        assert_eq!(card["data"]["assets"].as_array().unwrap().len(), 1);
        assert_eq!(card["data"]["assets"][0]["uri"], "https://example.com/main.png");
    }

    #[test]
    fn png_card_extracts_ccv2_and_ext_assets_and_polyglot_charx_reconciles_assets() {
        let ccv2 = json!({
            "spec": "chara_card_v2",
            "spec_version": "2.0",
            "data": { "name": "레거시봇", "description": "v2 설명" }
        });
        let ext_asset_bytes = b"GIF89a\x01\x00\x01\x00";
        let mut png = PNG_MAGIC.to_vec();
        png.extend_from_slice(&make_png_text_chunk(
            "chara",
            &B64.encode(serde_json::to_vec(&ccv2).unwrap()),
        ));
        png.extend_from_slice(&make_png_text_chunk(
            "chara-ext-asset_:0",
            &B64.encode(ext_asset_bytes),
        ));

        assert!(has_png_card_chunk(&png));
        assert!(!has_png_card_chunk(&PNG_MAGIC));

        let parsed_png = parse_png_card(&png).unwrap();
        assert_eq!(parsed_png.card["spec"], "chara_card_v3");
        assert_eq!(parsed_png.card["data"]["name"], "레거시봇");
        assert_eq!(parsed_png.assets.len(), 2);
        assert_eq!(parsed_png.assets[0].path, "assets/icon/main.png");
        assert_eq!(parsed_png.assets[1].path, "assets/other/png_asset_0.gif");
        assert_eq!(parsed_png.assets[1].data, ext_asset_bytes);

        let archive = CharxArchive {
            card: json!({
                "spec": "chara_card_v3",
                "spec_version": "3.0",
                "data": {
                    "name": "우이",
                    "assets": [
                        { "type": "x-risu-asset", "uri": "embeded://assets/other/stale.png", "name": "stale", "ext": "png" },
                        { "type": "x-risu-asset", "uri": "https://example.com/keep.png", "name": "remote", "ext": "png" }
                    ]
                }
            }),
            module_json: None,
            risum_assets: vec![vec![7, 8, 9]],
            assets: vec![
                CharxAsset {
                    path: "assets/icon/portrait.png".into(),
                    data: PNG_MAGIC.to_vec(),
                },
                CharxAsset {
                    path: "assets/other/smile.webp".into(),
                    data: b"RIFF\x10\x00\x00\x00WEBPVP8 ".to_vec(),
                },
            ],
            x_meta: BTreeMap::from([("info".into(), json!({ "v": 1 }))]),
            extra_entries: vec![CharxAsset {
                path: "readme.txt".into(),
                data: b"hello".to_vec(),
            }],
        };
        let charx_bytes = build_charx_bytes(&archive).unwrap();

        let mut polyglot = PNG_MAGIC.to_vec();
        polyglot.extend_from_slice(&charx_bytes);
        let parsed = parse_charx_bytes(&polyglot).unwrap();
        assert_eq!(parsed.card["data"]["name"], "우이");
        assert_eq!(parsed.risum_assets, vec![vec![7, 8, 9]]);
        assert_eq!(parsed.x_meta.get("info"), Some(&json!({ "v": 1 })));
        assert_eq!(parsed.extra_entries.len(), 1);
        assert_eq!(parsed.extra_entries[0].path, "readme.txt");

        let card_assets = parsed.card["data"]["assets"].as_array().unwrap();
        assert!(!card_assets
            .iter()
            .any(|a| a["uri"] == "embeded://assets/other/stale.png"));
        assert!(card_assets
            .iter()
            .any(|a| a["uri"] == "https://example.com/keep.png"));
        assert!(card_assets
            .iter()
            .any(|a| a["type"] == "icon" && a["name"] == "main"));
        assert!(card_assets
            .iter()
            .any(|a| a["uri"] == "embeded://assets/other/smile.webp"));
    }

    #[test]
    fn sanitize_rel_path_blocks_traversal_and_allows_double_dot_filenames() {
        assert_eq!(
            sanitize_rel_path("assets/other/foo..bar.png").unwrap(),
            "assets/other/foo..bar.png"
        );
        assert!(sanitize_rel_path("assets/../../evil.txt").is_err());
        assert!(sanitize_rel_path("assets\\evil.txt").is_err());
        assert!(sanitize_rel_path("/etc/passwd").is_err());
        assert!(sanitize_rel_path("C:/Windows/win.ini").is_err());
    }
}
