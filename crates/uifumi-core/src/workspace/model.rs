use crate::codec_risup::RisupCompressionMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const WORKSPACE_FORMAT_VERSION: u32 = 2;
pub const RESIDUAL_FORMAT_VERSION: u32 = 2;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_version: Option<u32>,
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
    pub formatting_order: Vec<Value>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selective_logic: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_probability: Option<bool>,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

pub(crate) fn default_insert_order() -> i64 {
    100
}
pub(crate) fn default_lore_mode() -> String {
    "normal".into()
}
pub(crate) fn default_lore_position() -> String {
    "before_char".into()
}
pub(crate) fn default_probability() -> i64 {
    100
}
pub(crate) fn default_trigger_event() -> String {
    "start".into()
}
pub(crate) fn default_regex_type() -> String {
    "editdisplay".into()
}
pub(crate) fn default_prompt_type() -> String {
    "plain".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LoreFrontmatter {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub keys: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selective_logic: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_probability: Option<bool>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LoreOrderFile {
    #[serde(default)]
    pub folders: Vec<LoreFolderRecord>,
    #[serde(default)]
    pub order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LoreFolderRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub entry_id: String,
    pub name: String,
    pub dir: String,
    #[serde(default = "default_insert_order")]
    pub insert_order: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_active: bool,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RegexItem {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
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
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct SimpleOrderFile {
    #[serde(default)]
    pub order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GreetingItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct GreetingOrderRecord {
    pub id: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct GreetingOrderFile {
    #[serde(default)]
    pub items: Vec<GreetingOrderRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct LuaTriggerItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_trigger_event")]
    pub event: String,
    #[serde(default)]
    pub trigger_id: String,
    #[serde(default)]
    pub low_level_access: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LuaOrderRecord {
    pub id: String,
    pub file: String,
    pub name: String,
    #[serde(default = "default_trigger_event")]
    pub event: String,
    #[serde(default)]
    pub trigger_id: String,
    #[serde(default)]
    pub low_level_access: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conditions: Vec<Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LuaOrderFile {
    #[serde(default)]
    pub triggers: Vec<LuaOrderRecord>,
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct PromptFrontmatter {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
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
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub extra: Map<String, Value>,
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
    pub lua_triggers: Vec<LuaTriggerItem>,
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
pub struct RawSidecar {
    #[serde(default)]
    pub residual_version: u32,
    pub kind: Option<ArtifactKind>,
    pub card: Option<Value>,
    pub module_json: Option<Value>,
    pub preset: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub present_keys: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub risup_prompt_template_stringified: bool,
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
pub struct RisumAssetRecord {
    pub file_path: String,
    pub name: String,
    pub uri: String,
    pub ext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncrementalSaveReport {
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    pub document: WorkspaceDocument,
    #[serde(skip)]
    pub snapshot: BTreeMap<String, Vec<u8>>,
}
