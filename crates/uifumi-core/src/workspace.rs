use crate::{
    codec_charx::{
        build_charx_bytes, ccv3_lore_to_risu, detect_magic_ext, normalize_regex_entry,
        normalize_zip_path, parse_charx_bytes, parse_json_card, parse_png_card, risu_lore_to_ccv3,
        CharxArchive, CharxAsset,
    },
    codec_risum::{build_risum, parse_risum},
    codec_risup::{build_risup, parse_risup, RisupArchive, RisupCompressionMode},
    frontmatter::{normalize_lf, parse_frontmatter, render_frontmatter},
    sections::{combine_lua_sections, parse_lua_sections, CodeSection},
    Result, UifumiError,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    #[default]
    Charx,
    Risum,
    Risup,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceManifest {
    pub kind: Option<ArtifactKind>,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub creator: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_level_access: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hide_icon: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_context: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_response: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formatting_order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LorebookItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub keys: String,
    #[serde(default)]
    pub secondary_keys: String,
    #[serde(default = "default_insert_order")]
    pub insert_order: i64,
    #[serde(default)]
    pub always_active: bool,
    #[serde(default)]
    pub selective: bool,
    #[serde(default)]
    pub use_regex: bool,
    #[serde(default = "default_lore_mode")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default = "default_lore_position")]
    pub position: String,
    #[serde(default)]
    pub depth: i64,
    #[serde(default = "default_probability")]
    pub probability: i64,
    #[serde(default)]
    pub content: String,
}

fn default_insert_order() -> i64 {
    100
}
fn default_lore_mode() -> String {
    "normal".into()
}
fn default_lore_position() -> String {
    "before_char".into()
}
fn default_probability() -> i64 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LoreFrontmatter {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    id: String,
    #[serde(default)]
    comment: String,
    #[serde(default)]
    keys: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    secondary_keys: String,
    #[serde(default = "default_insert_order")]
    insert_order: i64,
    #[serde(default)]
    always_active: bool,
    #[serde(default)]
    selective: bool,
    #[serde(default)]
    use_regex: bool,
    #[serde(default = "default_lore_mode")]
    mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder_id: Option<String>,
    #[serde(default = "default_lore_position")]
    position: String,
    #[serde(default)]
    depth: i64,
    #[serde(default = "default_probability")]
    probability: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LoreIndexFile {
    #[serde(default)]
    folders: Vec<LoreFolderRecord>,
    #[serde(default)]
    order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LoreFolderRecord {
    id: String,
    name: String,
    dir: String,
    #[serde(default = "default_insert_order")]
    insert_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RegexItem {
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub comment: String,
    #[serde(rename = "type", default = "default_regex_type")]
    pub regex_type: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub flag: String,
    #[serde(default)]
    pub able_flag: bool,
    #[serde(rename = "in", default)]
    pub in_pattern: String,
    #[serde(rename = "out", default)]
    pub out_pattern: String,
}

fn default_regex_type() -> String {
    "editdisplay".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GreetingItem {
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PromptBlockItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(rename = "type", default = "default_prompt_type")]
    pub block_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_end: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_role: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

fn default_prompt_type() -> String {
    "plain".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PromptFrontmatter {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    id: String,
    #[serde(rename = "type", default = "default_prompt_type")]
    block_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    type2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inner_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    range_start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    range_end: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cache_role: Option<String>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssetEntry {
    pub path: String,
    pub name: String,
    pub ext: String,
    pub size_bytes: u64,
    pub is_icon: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkspaceDocument {
    pub workspace_dir: String,
    pub kind: ArtifactKind,
    pub manifest: WorkspaceManifest,
    pub description: String,
    pub first_message: String,
    pub global_note: String,
    pub creator_notes: String,
    pub example_message: String,
    pub variables: String,
    pub toggles: String,
    pub background_html: String,
    pub greetings: Vec<GreetingItem>,
    pub lorebook: Vec<LorebookItem>,
    pub lua_sections: Vec<CodeSection>,
    pub regex_scripts: Vec<RegexItem>,
    pub trigger_scripts: Vec<Value>,
    pub prompts: Vec<PromptBlockItem>,
    pub assets: Vec<AssetEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSummary {
    pub workspace_dir: String,
    pub kind: ArtifactKind,
    pub name: String,
    pub lorebook_count: usize,
    pub greeting_count: usize,
    pub regex_count: usize,
    pub prompt_count: usize,
    pub asset_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackReport {
    pub output_path: String,
    pub kind: ArtifactKind,
    pub byte_size: u64,
    pub lorebook_count: usize,
    pub regex_count: usize,
    pub asset_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct RawSidecar {
    pub kind: Option<ArtifactKind>,
    pub card: Option<Value>,
    pub module_json: Option<Value>,
    pub preset: Option<Value>,
    #[serde(default)]
    pub risup_envelope: Map<String, Value>,
    #[serde(default)]
    pub risup_compression: RisupCompressionMode,
    #[serde(default)]
    pub x_meta: BTreeMap<String, Value>,
    #[serde(default)]
    pub extra_entries_b64: Vec<(String, String)>,
    #[serde(default)]
    pub risum_asset_map: Vec<RisumAssetRecord>,
    #[serde(default)]
    pub charx_risum_assets_b64: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RisumAssetRecord {
    pub file_path: String,
    pub name: String,
    pub uri: String,
    pub ext: String,
}

pub fn sanitize_slug(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        let ok = ch.is_alphanumeric()
            || ('\u{AC00}'..='\u{D7A3}').contains(&ch)
            || ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{4E00}'..='\u{9FFF}').contains(&ch);
        if ok {
            out.push(ch);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("part")
    ));
    fs::write(&tmp, bytes)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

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

pub(crate) fn read_raw_sidecar(workspace_dir: &Path) -> RawSidecar {
    let p = workspace_dir.join(".uifumi").join("raw.json");
    fs::read_to_string(p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(crate) fn write_raw_sidecar(workspace_dir: &Path, raw: &RawSidecar) -> Result<()> {
    let p = workspace_dir.join(".uifumi").join("raw.json");
    let bytes = serde_json::to_vec_pretty(raw)?;
    write_atomic(&p, &bytes)
}

fn extract_primary_lua(triggers: &[Value]) -> String {
    for trig in triggers {
        if let Some(effects) = trig.get("effect").and_then(|v| v.as_array()) {
            for eff in effects {
                let is_lua = eff
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|t| t == "triggerlua")
                    .unwrap_or(true);
                if is_lua {
                    if let Some(code) = eff.get("code").and_then(|v| v.as_str()) {
                        return code.to_string();
                    }
                }
            }
        }
    }
    String::new()
}

fn merge_primary_lua(triggers: &[Value], lua_code: &str) -> Vec<Value> {
    let mut list = triggers.to_vec();
    for trig in &mut list {
        if let Some(effects) = trig.get_mut("effect").and_then(|v| v.as_array_mut()) {
            for eff in effects {
                let is_lua = eff
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|t| t == "triggerlua")
                    .unwrap_or(true);
                if is_lua && eff.get("code").is_some() {
                    if let Some(obj) = eff.as_object_mut() {
                        obj.insert("type".into(), Value::String("triggerlua".into()));
                        obj.insert("code".into(), Value::String(lua_code.to_string()));
                        return list;
                    }
                }
            }
        }
    }
    if !lua_code.trim().is_empty() {
        list.insert(
            0,
            json!({
                "comment": "",
                "type": "start",
                "conditions": [],
                "effect": [{ "type": "triggerlua", "code": lua_code }],
                "lowLevelAccess": false
            }),
        );
    }
    list
}

fn parse_risu_lore_entries(raw_entries: &[Value]) -> Vec<LorebookItem> {
    raw_entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let mode = e
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("normal")
                .to_string();
            let id = e
                .get("id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    if mode == "folder" {
                        e.get("key").and_then(|v| v.as_str()).map(|s| s.to_string())
                    } else {
                        None
                    }
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("lore_{:04}", i + 1));
            LorebookItem {
                id,
                file_path: String::new(),
                comment: e
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .or_else(|| e.get("name").and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_string(),
                keys: e
                    .get("key")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                secondary_keys: e
                    .get("secondkey")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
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
                content: e
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            }
        })
        .collect()
}

fn lore_item_to_risu_value(item: &LorebookItem) -> Value {
    let mut map = Map::new();
    if item.mode == "folder" {
        let key = if !item.keys.is_empty() {
            item.keys.clone()
        } else if item.id.starts_with("folder:") {
            item.id.clone()
        } else {
            format!("folder:{}", item.id)
        };
        map.insert("key".into(), Value::String(key));
        map.insert("secondkey".into(), Value::String(String::new()));
        map.insert("comment".into(), Value::String(item.comment.clone()));
        map.insert("content".into(), Value::String(String::new()));
        map.insert("mode".into(), Value::String("folder".into()));
        map.insert("insertorder".into(), json!(item.insert_order));
        map.insert("alwaysActive".into(), Value::Bool(false));
        map.insert("selective".into(), Value::Bool(false));
        map.insert("useRegex".into(), Value::Bool(false));
        return Value::Object(map);
    }
    if !item.id.is_empty() {
        map.insert("id".into(), Value::String(item.id.clone()));
    }
    map.insert("key".into(), Value::String(item.keys.clone()));
    map.insert("secondkey".into(), Value::String(item.secondary_keys.clone()));
    map.insert("comment".into(), Value::String(item.comment.clone()));
    map.insert("content".into(), Value::String(item.content.clone()));
    map.insert("mode".into(), Value::String(item.mode.clone()));
    map.insert("insertorder".into(), json!(item.insert_order));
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
    if let Some(ref fid) = item.folder_id {
        if !fid.is_empty() {
            map.insert("folder".into(), Value::String(fid.clone()));
        }
    }
    Value::Object(map)
}

fn parse_regex_entries(raw: &[Value]) -> Vec<RegexItem> {
    raw.iter()
        .map(|val| {
            let mut copy = val.clone();
            normalize_regex_entry(&mut copy);
            RegexItem {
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
            }
        })
        .collect()
}

fn regex_item_to_value(item: &RegexItem) -> Value {
    let mut map = Map::new();
    map.insert("comment".into(), Value::String(item.comment.clone()));
    map.insert("in".into(), Value::String(item.in_pattern.clone()));
    map.insert("out".into(), Value::String(item.out_pattern.clone()));
    map.insert(
        "type".into(),
        Value::String(crate::codec_charx::normalize_regex_type(&item.regex_type)),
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
    if matches!(item.block_type.as_str(), "plain" | "jailbreak" | "cot" | "chatML")
        || !item.text.is_empty()
    {
        map.insert("text".into(), Value::String(item.text.clone()));
    }
    Value::Object(map)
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
                "main".into(),
                "description".into(),
                "personaPrompt".into(),
                "lorebook".into(),
                "chats".into(),
                "lastChat".into(),
                "jailbreak".into(),
                "globalNote".into(),
                "authorNote".into(),
                "postEverything".into(),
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
            file_path: "prompts/001_plain_main.md".into(),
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
        lua_sections: Vec::new(),
        regex_scripts: Vec::new(),
        trigger_scripts: Vec::new(),
        prompts,
        assets: Vec::new(),
    };

    let raw = RawSidecar {
        kind: Some(kind),
        ..Default::default()
    };
    write_raw_sidecar(workspace_dir, &raw)?;
    save_workspace(workspace_dir, &doc)?;
    load_workspace(workspace_dir)
}

pub fn unpack_to_dir(source_file: &Path, target_dir: &Path) -> Result<WorkspaceSummary> {
    let bytes = fs::read(source_file)?;
    let ext = source_file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let fallback_name = source_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace")
        .to_string();

    fs::create_dir_all(target_dir)?;

    match ext.as_str() {
        "charx" | "png" | "json" => {
            let archive = match ext.as_str() {
                "png" => parse_png_card(&bytes)?,
                "json" => parse_json_card(&bytes)?,
                _ => parse_charx_bytes(&bytes)?,
            };
            unpack_charx_archive(archive, target_dir, &fallback_name)
        }
        "risum" => {
            let archive = parse_risum(&bytes)?;
            unpack_risum_archive(archive.module_json, archive.assets, target_dir, &fallback_name)
        }
        "risup" => {
            let archive = parse_risup(&bytes)?;
            unpack_risup_archive(archive, target_dir, &fallback_name)
        }
        _ => Err(UifumiError::Format(format!(
            "지원하지 않는 파일 형식입니다: .{ext}"
        ))),
    }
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
    let lua_code = extract_primary_lua(&triggers);
    let lua_sections = parse_lua_sections(&lua_code);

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
                    file_path: format!("greetings/{:03}.md", i + 1),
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

    let raw = RawSidecar {
        kind: Some(ArtifactKind::Charx),
        card: Some(archive.card.clone()),
        module_json: archive.module_json.clone(),
        preset: None,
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
        lua_sections,
        regex_scripts: parse_regex_entries(&regex_raw),
        trigger_scripts: triggers,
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
        let rel = format!("assets/{idx:04}_{slug}.{ext}");
        write_atomic(&target_dir.join(&rel), bytes)?;
        risum_asset_map.push(RisumAssetRecord {
            file_path: rel,
            name: asset_name,
            uri,
            ext,
        });
    }

    let raw = RawSidecar {
        kind: Some(ArtifactKind::Risum),
        module_json: Some(module_json.clone()),
        risum_asset_map,
        ..Default::default()
    };
    write_raw_sidecar(target_dir, &raw)?;

    let triggers = mod_obj
        .get("trigger")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let lua_sections = parse_lua_sections(&extract_primary_lua(&triggers));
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
        variables: String::new(),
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
        lua_sections,
        regex_scripts: parse_regex_entries(&regex_raw),
        trigger_scripts: triggers,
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

    let raw = RawSidecar {
        kind: Some(ArtifactKind::Risup),
        preset: Some(archive.preset.clone()),
        risup_envelope: archive.envelope_extras,
        risup_compression: archive.compression_mode,
        ..Default::default()
    };
    write_raw_sidecar(target_dir, &raw)?;

    let prompts_raw = preset
        .get("promptTemplate")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let regex_raw = preset
        .get("regex")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let formatting_order: Vec<String> = preset
        .get("formatingOrder")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let manifest = WorkspaceManifest {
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
        lua_sections: Vec::new(),
        regex_scripts: parse_regex_entries(&regex_raw),
        trigger_scripts: Vec::new(),
        prompts: parse_prompt_blocks(&prompts_raw),
        assets: Vec::new(),
    };

    save_workspace(target_dir, &doc)?;
    let loaded = load_workspace(target_dir)?;
    Ok(summarize(&loaded))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncrementalSaveReport {
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    #[serde(skip)]
    pub snapshot: BTreeMap<String, Vec<u8>>,
}

pub fn materialize_workspace_files(doc: &WorkspaceDocument) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();

    let mut manifest = doc.manifest.clone();
    manifest.kind = Some(doc.kind);
    let manifest_yaml = serde_yml::to_string(&manifest)?;
    files.insert("uifumi.yaml".into(), manifest_yaml.into_bytes());

    match doc.kind {
        ArtifactKind::Charx => {
            put_text_if_nonempty(&mut files, "description.md", &doc.description, true);
            put_text_if_nonempty(&mut files, "first-message.md", &doc.first_message, true);
            put_text_if_nonempty(&mut files, "global-note.md", &doc.global_note, false);
            put_text_if_nonempty(&mut files, "creator-notes.md", &doc.creator_notes, false);
            put_text_if_nonempty(&mut files, "example-message.md", &doc.example_message, false);
            put_text_if_nonempty(&mut files, "variables.txt", &doc.variables, false);
            put_text_if_nonempty(&mut files, "toggles.txt", &doc.toggles, false);
            put_text_if_nonempty(
                &mut files,
                "styles/background.html",
                &doc.background_html,
                false,
            );
            materialize_greetings(&mut files, &doc.greetings);
            materialize_lorebook(&mut files, &doc.lorebook)?;
            materialize_lua(&mut files, &doc.lua_sections)?;
            materialize_regex(&mut files, &doc.regex_scripts)?;
            materialize_triggers(&mut files, &doc.trigger_scripts)?;
        }
        ArtifactKind::Risum => {
            put_text_if_nonempty(&mut files, "description.md", &doc.description, true);
            put_text_if_nonempty(&mut files, "toggles.txt", &doc.toggles, false);
            put_text_if_nonempty(
                &mut files,
                "styles/background.html",
                &doc.background_html,
                false,
            );
            materialize_lorebook(&mut files, &doc.lorebook)?;
            materialize_lua(&mut files, &doc.lua_sections)?;
            materialize_regex(&mut files, &doc.regex_scripts)?;
            materialize_triggers(&mut files, &doc.trigger_scripts)?;
        }
        ArtifactKind::Risup => {
            put_text_if_nonempty(&mut files, "main-prompt.md", &doc.description, false);
            put_text_if_nonempty(&mut files, "jailbreak.md", &doc.first_message, false);
            put_text_if_nonempty(&mut files, "global-note.md", &doc.global_note, false);
            put_text_if_nonempty(&mut files, "toggles.txt", &doc.toggles, true);
            put_text_if_nonempty(&mut files, "variables.txt", &doc.variables, true);
            materialize_prompts(&mut files, &doc.prompts)?;
            materialize_regex(&mut files, &doc.regex_scripts)?;
        }
    }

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
    let next_map = materialize_workspace_files(doc)?;

    let mut active_lore_dirs: HashSet<PathBuf> = HashSet::new();
    let lore_root = workspace_dir.join("lorebook");
    let mut folder_counter = 0usize;
    for item in &doc.lorebook {
        if item.mode == "folder" {
            folder_counter += 1;
            let slug = sanitize_slug(&item.comment, &format!("folder_{folder_counter:02}"));
            let dir_path = lore_root.join(format!("{folder_counter:02}_{slug}"));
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
        for rel_dir in ["greetings", "lorebook", "scripts/lua", "scripts/regex", "prompts"] {
            let dir = workspace_dir.join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
            prune_empty_dirs_under(&dir, &active_lore_dirs);
        }
    }

    Ok(IncrementalSaveReport {
        written,
        deleted,
        snapshot: next_map,
    })
}

pub fn save_workspace(workspace_dir: &Path, doc: &WorkspaceDocument) -> Result<()> {
    save_workspace_incremental(workspace_dir, None, doc)?;
    Ok(())
}

fn materialize_greetings(files: &mut BTreeMap<String, Vec<u8>>, greetings: &[GreetingItem]) {
    for (idx, g) in greetings.iter().enumerate() {
        let rel = format!("greetings/{:03}.md", idx + 1);
        files.insert(rel, normalize_lf(&g.content).into_bytes());
    }
}

fn materialize_lorebook(
    files: &mut BTreeMap<String, Vec<u8>>,
    lorebook: &[LorebookItem],
) -> Result<()> {
    if lorebook.is_empty() {
        return Ok(());
    }

    let mut folder_dirs: HashMap<String, String> = HashMap::new();
    let mut folders = Vec::new();
    let mut folder_counter = 0usize;

    for item in lorebook {
        if item.mode == "folder" {
            folder_counter += 1;
            let fid = if !item.keys.is_empty() {
                item.keys.clone()
            } else if !item.id.is_empty() {
                item.id.clone()
            } else {
                format!("folder:{}", Uuid::new_v4())
            };
            let slug = sanitize_slug(&item.comment, &format!("folder_{folder_counter:02}"));
            let dir_name = format!("{folder_counter:02}_{slug}");
            folder_dirs.insert(fid.clone(), dir_name.clone());
            folders.push(LoreFolderRecord {
                id: fid,
                name: item.comment.clone(),
                dir: dir_name,
                insert_order: item.insert_order,
            });
        }
    }

    let mut order = Vec::new();
    let mut file_counter = 0usize;
    let mut used_paths: HashSet<String> = HashSet::new();

    for item in lorebook {
        if item.mode == "folder" {
            let fid = if !item.keys.is_empty() {
                item.keys.clone()
            } else {
                item.id.clone()
            };
            order.push(format!("folder:{fid}"));
            continue;
        }
        file_counter += 1;
        let slug = sanitize_slug(&item.comment, &format!("entry_{file_counter:03}"));
        let sub_dir = item
            .folder_id
            .as_ref()
            .and_then(|fid| folder_dirs.get(fid))
            .cloned();

        let mut rel = match &sub_dir {
            Some(d) => format!("{d}/{file_counter:03}_{slug}.md"),
            None => format!("{file_counter:03}_{slug}.md"),
        };
        if used_paths.contains(&rel) {
            rel = match &sub_dir {
                Some(d) => format!("{d}/{file_counter:03}_{slug}_{}.md", used_paths.len()),
                None => format!("{file_counter:03}_{slug}_{}.md", used_paths.len()),
            };
        }
        used_paths.insert(rel.clone());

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
        };
        let rendered = render_frontmatter(&fm, &item.content)?;
        files.insert(format!("lorebook/{rel}"), rendered.into_bytes());
        order.push(rel);
    }

    let index = LoreIndexFile { folders, order };
    let index_yaml = serde_yml::to_string(&index)?;
    files.insert("lorebook/_index.yaml".into(), index_yaml.into_bytes());
    Ok(())
}

fn materialize_lua(
    files: &mut BTreeMap<String, Vec<u8>>,
    sections: &[CodeSection],
) -> Result<()> {
    if sections.is_empty() {
        return Ok(());
    }
    let mut index_names = Vec::new();
    for (idx, sec) in sections.iter().enumerate() {
        let slug = sanitize_slug(&sec.name, &format!("section_{:03}", idx + 1));
        let file = format!("{:03}_{slug}.lua", idx + 1);
        files.insert(
            format!("scripts/lua/{file}"),
            normalize_lf(&sec.content).into_bytes(),
        );
        index_names.push((file, sec.name.clone()));
    }
    let idx_yaml = serde_yml::to_string(&index_names)?;
    files.insert("scripts/lua/_index.yaml".into(), idx_yaml.into_bytes());
    Ok(())
}

fn materialize_regex(
    files: &mut BTreeMap<String, Vec<u8>>,
    scripts: &[RegexItem],
) -> Result<()> {
    for (idx, item) in scripts.iter().enumerate() {
        let slug = sanitize_slug(&item.comment, &format!("rule_{:03}", idx + 1));
        let file = format!("scripts/regex/{:03}_{slug}.yaml", idx + 1);
        let mut clean = item.clone();
        clean.file_path = String::new();
        let yaml = serde_yml::to_string(&clean)?;
        files.insert(file, yaml.into_bytes());
    }
    Ok(())
}

fn materialize_triggers(files: &mut BTreeMap<String, Vec<u8>>, triggers: &[Value]) -> Result<()> {
    let non_pure_lua = triggers.iter().any(|t| {
        let effects = t.get("effect").and_then(|v| v.as_array());
        match effects {
            Some(arr) => arr
                .iter()
                .any(|e| e.get("type").and_then(|v| v.as_str()) != Some("triggerlua")),
            None => true,
        }
    });
    if !non_pure_lua {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(triggers)?;
    files.insert("scripts/triggers.json".into(), bytes);
    Ok(())
}

fn materialize_prompts(
    files: &mut BTreeMap<String, Vec<u8>>,
    prompts: &[PromptBlockItem],
) -> Result<()> {
    for (idx, p) in prompts.iter().enumerate() {
        let label = p.name.as_deref().unwrap_or(&p.block_type);
        let slug = sanitize_slug(label, &format!("block_{:03}", idx + 1));
        let file = format!("prompts/{:03}_{}_{slug}.md", idx + 1, p.block_type);
        let fm = PromptFrontmatter {
            id: if p.id.is_empty() {
                format!("prompt_{:03}", idx + 1)
            } else {
                p.id.clone()
            },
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
        files.insert(file, rendered.into_bytes());
    }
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
    let manifest: WorkspaceManifest = serde_yml::from_str(&fs::read_to_string(&manifest_path)?)?;
    let raw = read_raw_sidecar(workspace_dir);
    let kind = manifest
        .kind
        .or(raw.kind)
        .unwrap_or(ArtifactKind::Charx);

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
    let lua_sections = load_lua_dir(workspace_dir)?;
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
        lua_sections,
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
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for (idx, p) in files.iter().enumerate() {
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("greeting.md");
        out.push(GreetingItem {
            file_path: format!("greetings/{name}"),
            title: format!("대체 인사말 {}", idx + 1),
            content: read_text_opt(p),
        });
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
    let index: LoreIndexFile = fs::read_to_string(dir.join("_index.yaml"))
        .ok()
        .and_then(|s| serde_yml::from_str(&s).ok())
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
        let (fm, body): (LoreFrontmatter, String) = parse_frontmatter(&text)?;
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
            comment: if fm.comment.is_empty() {
                stem
            } else {
                fm.comment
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
            content: body.trim_end_matches('\n').to_string(),
        })
    };

    for token in &index.order {
        if let Some(fid) = token.strip_prefix("folder:") {
            if let Some(f) = folder_by_id.get(fid) {
                seen_folders.insert(fid.to_string());
                items.push(LorebookItem {
                    id: f.id.clone(),
                    file_path: format!("lorebook/{}", f.dir),
                    comment: f.name.clone(),
                    keys: f.id.clone(),
                    insert_order: f.insert_order,
                    mode: "folder".into(),
                    ..Default::default()
                });
            }
        } else if existing_md.contains(token) && seen_md.insert(token.clone()) {
            items.push(read_entry(token, &folder_by_dir)?);
        }
    }

    for (fid, f) in &folder_by_id {
        if !seen_folders.contains(fid) {
            items.push(LorebookItem {
                id: f.id.clone(),
                file_path: format!("lorebook/{}", f.dir),
                comment: f.name.clone(),
                keys: f.id.clone(),
                insert_order: f.insert_order,
                mode: "folder".into(),
                ..Default::default()
            });
        }
    }

    for rel in all_md {
        if seen_md.insert(rel.clone()) {
            items.push(read_entry(&rel, &folder_by_dir)?);
        }
    }

    Ok(items)
}

fn load_lua_dir(workspace_dir: &Path) -> Result<Vec<CodeSection>> {
    let dir = workspace_dir.join("scripts").join("lua");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let idx: Vec<(String, String)> = fs::read_to_string(dir.join("_index.yaml"))
        .ok()
        .and_then(|s| serde_yml::from_str(&s).ok())
        .unwrap_or_default();
    let name_map: HashMap<String, String> = idx.into_iter().collect();

    let mut files: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("lua"))
        .collect();
    files.sort();

    let mut sections = Vec::new();
    for p in files {
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("main.lua")
            .to_string();
        let name = name_map.get(&fname).cloned().unwrap_or_else(|| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("main")
                .to_string()
        });
        sections.push(CodeSection {
            name,
            content: read_text_opt(&p),
        });
    }
    Ok(sections)
}

fn load_regex_dir(workspace_dir: &Path) -> Result<Vec<RegexItem>> {
    let dir = workspace_dir.join("scripts").join("regex");
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| {
            p.is_file()
                && matches!(
                    p.extension().and_then(|s| s.to_str()),
                    Some("yaml") | Some("yml")
                )
        })
        .collect();
    files.sort();
    let mut out = Vec::new();
    for p in files {
        let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if let Ok(mut item) = serde_yml::from_str::<RegexItem>(&fs::read_to_string(&p)?) {
            item.file_path = format!("scripts/regex/{fname}");
            out.push(item);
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
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for (idx, p) in files.iter().enumerate() {
        let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let (fm, body): (PromptFrontmatter, String) = parse_frontmatter(&fs::read_to_string(p)?)?;
        out.push(PromptBlockItem {
            id: if fm.id.is_empty() {
                format!("prompt_{:03}", idx + 1)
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
        });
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

fn pack_charx(workspace_dir: &Path, doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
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
    let lua_combined = combine_lua_sections(&doc.lua_sections);
    let merged_triggers = merge_primary_lua(&doc.trigger_scripts, &lua_combined);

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
        data.insert(
            "character_book".into(),
            json!({ "entries": lore_ccv3 }),
        );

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
        }
        if let Some(v) = doc.manifest.hide_icon {
            m.insert("hideIcon".into(), Value::Bool(v));
        }
        if !doc.toggles.is_empty() {
            m.insert(
                "customModuleToggle".into(),
                Value::String(doc.toggles.clone()),
            );
        }
    }

    let mut charx_assets = Vec::new();
    for a in &doc.assets {
        let full = workspace_dir.join(a.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Ok(bytes) = fs::read(&full) {
            charx_assets.push(CharxAsset {
                path: a.path.clone(),
                data: bytes,
            });
        }
    }

    let extra_entries: Vec<CharxAsset> = raw
        .extra_entries_b64
        .iter()
        .filter_map(|(p, b64)| {
            B64.decode(b64)
                .ok()
                .map(|data| CharxAsset { path: p.clone(), data })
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

fn pack_risum(workspace_dir: &Path, doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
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
    let lua_combined = combine_lua_sections(&doc.lua_sections);
    let merged_triggers = merge_primary_lua(&doc.trigger_scripts, &lua_combined);

    let mut asset_tuples: Vec<Value> = Vec::new();
    let mut asset_buffers: Vec<Vec<u8>> = Vec::new();

    let mut seen_paths = HashSet::new();
    for rec in &raw.risum_asset_map {
        let full = workspace_dir.join(rec.file_path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Ok(bytes) = fs::read(&full) {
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
        if let Ok(bytes) = fs::read(&full) {
            asset_tuples.push(json!([a.name, "", a.ext]));
            asset_buffers.push(bytes);
        }
    }

    let target_mod = if module_json.get("module").is_some() {
        module_json.get_mut("module")
    } else {
        Some(&mut module_json)
    };
    if let Some(m) = target_mod.and_then(|v| v.as_object_mut()) {
        m.insert("name".into(), Value::String(doc.manifest.name.clone()));
        m.insert("description".into(), Value::String(doc.description.clone()));
        m.insert("lorebook".into(), Value::Array(lore_risu));
        m.insert("regex".into(), Value::Array(regex_vals));
        m.insert("trigger".into(), Value::Array(merged_triggers));
        m.insert("assets".into(), Value::Array(asset_tuples));
        if let Some(v) = doc.manifest.low_level_access {
            m.insert("lowLevelAccess".into(), Value::Bool(v));
        }
        if let Some(v) = doc.manifest.hide_icon {
            m.insert("hideIcon".into(), Value::Bool(v));
        }
        if let Some(ref ns) = doc.manifest.module_namespace {
            m.insert("namespace".into(), Value::String(ns.clone()));
        }
        if !doc.toggles.is_empty() {
            m.insert(
                "customModuleToggle".into(),
                Value::String(doc.toggles.clone()),
            );
        }
        if !doc.background_html.is_empty() {
            m.insert(
                "backgroundEmbedding".into(),
                Value::String(doc.background_html.clone()),
            );
        }
    }

    build_risum(&module_json, &asset_buffers)
}

fn pack_risup(doc: &WorkspaceDocument, raw: &RawSidecar) -> Result<Vec<u8>> {
    let mut preset = raw.preset.clone().unwrap_or_else(|| json!({}));
    if let Some(obj) = preset.as_object_mut() {
        obj.insert("name".into(), Value::String(doc.manifest.name.clone()));
        if !doc.description.is_empty() || obj.contains_key("mainPrompt") {
            obj.insert("mainPrompt".into(), Value::String(doc.description.clone()));
        }
        if !doc.first_message.is_empty() || obj.contains_key("jailbreak") {
            obj.insert("jailbreak".into(), Value::String(doc.first_message.clone()));
        }
        if !doc.global_note.is_empty() || obj.contains_key("globalNote") {
            obj.insert("globalNote".into(), Value::String(doc.global_note.clone()));
        }
        if let Some(v) = doc.manifest.temperature {
            obj.insert("temperature".into(), json!(v));
        }
        if let Some(v) = doc.manifest.max_context {
            obj.insert("maxContext".into(), json!(v));
        }
        if let Some(v) = doc.manifest.max_response {
            obj.insert("maxResponse".into(), json!(v));
        }
        if let Some(v) = doc.manifest.frequency_penalty {
            obj.insert("frequencyPenalty".into(), json!(v));
        }
        if let Some(v) = doc.manifest.presence_penalty {
            obj.insert("PresensePenalty".into(), json!(v));
        }
        if let Some(ref v) = doc.manifest.ai_model {
            obj.insert("aiModel".into(), Value::String(v.clone()));
        }
        if !doc.manifest.formatting_order.is_empty() {
            obj.insert(
                "formatingOrder".into(),
                Value::Array(
                    doc.manifest
                        .formatting_order
                        .iter()
                        .map(|s| Value::String(s.clone()))
                        .collect(),
                ),
            );
        }
        obj.insert(
            "customPromptTemplateToggle".into(),
            Value::String(doc.toggles.clone()),
        );
        obj.insert(
            "templateDefaultVariables".into(),
            Value::String(doc.variables.clone()),
        );
        obj.insert(
            "promptTemplate".into(),
            Value::Array(doc.prompts.iter().map(prompt_block_to_value).collect()),
        );
        obj.insert(
            "regex".into(),
            Value::Array(doc.regex_scripts.iter().map(regex_item_to_value).collect()),
        );
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_save_preserves_external_agent_edits() {
        let dir = std::env::temp_dir().join(format!("uifumi_inc_test_{}", Uuid::new_v4()));
        init_workspace(&dir, ArtifactKind::Charx, "TestBot").unwrap();

        let mut doc = load_workspace(&dir).unwrap();
        doc.lorebook.push(LorebookItem {
            id: "lore_1".into(),
            comment: "Library".into(),
            keys: "book".into(),
            insert_order: 100,
            mode: "normal".into(),
            position: "before_char".into(),
            probability: 100,
            content: "Original lore".into(),
            ..Default::default()
        });
        save_workspace(&dir, &doc).unwrap();

        let loaded = load_workspace(&dir).unwrap();
        let baseline = materialize_workspace_files(&loaded).unwrap();

        // Simulate external agent editing lorebook/001_library.md and creating lorebook/099_agent.md
        let lore1_path = dir.join("lorebook").join("001_library.md");
        let existing_lore1 = fs::read_to_string(&lore1_path).unwrap();
        fs::write(&lore1_path, existing_lore1.replace("Original lore", "Agent updated lore")).unwrap();
        fs::write(
            dir.join("lorebook").join("099_agent.md"),
            "---\ncomment: AgentNote\nkeys: agent\n---\nCreated by external agent\n",
        )
        .unwrap();

        // Simultaneously GUI edits only first_message and triggers incremental save
        let mut gui_doc = loaded.clone();
        gui_doc.first_message = "GUI updated first message".into();
        let report = save_workspace_incremental(&dir, Some(&baseline), &gui_doc).unwrap();

        assert_eq!(report.written, vec!["first-message.md".to_string()]);
        assert!(report.deleted.is_empty());

        let reloaded = load_workspace(&dir).unwrap();
        assert_eq!(reloaded.first_message, "GUI updated first message");
        assert!(reloaded.lorebook.iter().any(|l| l.content.contains("Agent updated lore")));
        assert!(reloaded.lorebook.iter().any(|l| l.content.contains("Created by external agent")));

        let _ = fs::remove_dir_all(&dir);
    }
}
