use crate::codec_risup::RisupCompressionMode;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const WORKSPACE_FORMAT_VERSION: u32 = 2;
pub const RESIDUAL_FORMAT_VERSION: u32 = 2;

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn deserialize_null_or<'de, D, T>(
    deserializer: D,
    fallback: impl FnOnce() -> T,
) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_else(fallback))
}

fn deserialize_insert_order<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    deserialize_null_or(deserializer, default_insert_order)
}

fn deserialize_lore_mode<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    deserialize_null_or(deserializer, default_lore_mode)
}

fn deserialize_lore_position<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    deserialize_null_or(deserializer, default_lore_position)
}

fn deserialize_probability<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    deserialize_null_or(deserializer, default_probability)
}

fn deserialize_trigger_event<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    deserialize_null_or(deserializer, default_trigger_event)
}

fn deserialize_regex_type<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    deserialize_null_or(deserializer, default_regex_type)
}

fn deserialize_prompt_type<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    deserialize_null_or(deserializer, default_prompt_type)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    #[default]
    Charx,
    Risum,
    Risup,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WorkspaceManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub format_version: Option<u32>,
    #[cfg_attr(test, ts(optional = nullable))]
    pub kind: Option<ArtifactKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub uimori_kind: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub creator: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub module_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub module_namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub low_level_access: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub hide_icon: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "number"))]
    pub max_context: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "number"))]
    pub max_response: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub frequency_penalty: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub presence_penalty: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub ai_model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional = nullable, type = "unknown[]"))]
    pub formatting_order: Vec<Value>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct ManifestFile {
    #[serde(default)]
    pub format_version: Option<u32>,
    #[serde(default)]
    pub kind: Option<ArtifactKind>,
    #[serde(default)]
    pub uimori_kind: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub version: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub creator: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub module_id: Option<String>,
    #[serde(default)]
    pub module_namespace: Option<String>,
    #[serde(default)]
    pub low_level_access: Option<bool>,
    #[serde(default)]
    pub hide_icon: Option<bool>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub max_context: Option<i64>,
    #[serde(default)]
    pub max_response: Option<i64>,
    #[serde(default)]
    pub frequency_penalty: Option<f64>,
    #[serde(default)]
    pub presence_penalty: Option<f64>,
    #[serde(default)]
    pub ai_model: Option<String>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub formatting_order: Vec<Value>,
}

impl From<ManifestFile> for WorkspaceManifest {
    fn from(m: ManifestFile) -> Self {
        Self {
            format_version: m.format_version,
            kind: m.kind,
            uimori_kind: m.uimori_kind,
            name: m.name,
            version: m.version,
            creator: m.creator,
            tags: m.tags,
            module_id: m.module_id,
            module_namespace: m.module_namespace,
            low_level_access: m.low_level_access,
            hide_icon: m.hide_icon,
            temperature: m.temperature,
            max_context: m.max_context,
            max_response: m.max_response,
            frequency_penalty: m.frequency_penalty,
            presence_penalty: m.presence_penalty,
            ai_model: m.ai_model,
            formatting_order: m.formatting_order,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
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
    #[cfg_attr(test, ts(type = "number"))]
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
    #[cfg_attr(test, ts(optional = nullable))]
    pub folder_id: Option<String>,
    #[serde(default = "default_lore_position")]
    pub position: String,
    #[serde(default)]
    #[cfg_attr(test, ts(type = "number"))]
    pub depth: i64,
    #[serde(default = "default_probability")]
    #[cfg_attr(test, ts(type = "number"))]
    pub probability: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "number"))]
    pub selective_logic: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub use_probability: Option<bool>,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(test, ts(optional = nullable, type = "Record<string, unknown>"))]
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

#[derive(Debug, Serialize)]
pub(crate) struct LoreFrontmatterRef<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    pub id: &'a str,
    pub comment: &'a str,
    pub keys: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub secondary_keys: &'a str,
    pub insert_order: i64,
    pub always_active: bool,
    pub selective: bool,
    pub use_regex: bool,
    pub mode: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<&'a str>,
    pub position: &'a str,
    pub depth: i64,
    pub probability: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selective_logic: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_probability: Option<bool>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub extra: &'a Map<String, Value>,
}

impl LorebookItem {
    pub(crate) fn as_frontmatter_ref(&self) -> LoreFrontmatterRef<'_> {
        LoreFrontmatterRef {
            id: &self.id,
            comment: &self.comment,
            keys: &self.keys,
            secondary_keys: &self.secondary_keys,
            insert_order: self.insert_order,
            always_active: self.always_active,
            selective: self.selective,
            use_regex: self.use_regex,
            mode: &self.mode,
            folder_id: self.folder_id.as_deref(),
            position: &self.position,
            depth: self.depth,
            probability: self.probability,
            enabled: self.enabled,
            selective_logic: self.selective_logic,
            use_probability: self.use_probability,
            extra: &self.extra,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LoreFrontmatter {
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comment: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub keys: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub secondary_keys: String,
    #[serde(
        default = "default_insert_order",
        deserialize_with = "deserialize_insert_order"
    )]
    pub insert_order: i64,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub always_active: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub selective: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub use_regex: bool,
    #[serde(
        default = "default_lore_mode",
        deserialize_with = "deserialize_lore_mode"
    )]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(
        default = "default_lore_position",
        deserialize_with = "deserialize_lore_position"
    )]
    pub position: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub depth: i64,
    #[serde(
        default = "default_probability",
        deserialize_with = "deserialize_probability"
    )]
    pub probability: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selective_logic: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_probability: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Map::is_empty"
    )]
    pub extra: Map<String, Value>,
}

impl LoreFrontmatter {
    pub(crate) fn into_item(
        self,
        file_path: String,
        stem: String,
        inferred_folder: Option<String>,
        has_fm: bool,
        content: String,
    ) -> LorebookItem {
        LorebookItem {
            id: if self.id.is_empty() {
                stem.clone()
            } else {
                self.id
            },
            file_path,
            comment: if has_fm || !self.comment.is_empty() {
                self.comment
            } else {
                stem
            },
            keys: self.keys,
            secondary_keys: self.secondary_keys,
            insert_order: self.insert_order,
            always_active: self.always_active,
            selective: self.selective,
            use_regex: self.use_regex,
            mode: self.mode,
            folder_id: self.folder_id.or(inferred_folder),
            position: self.position,
            depth: self.depth,
            probability: self.probability,
            enabled: self.enabled,
            selective_logic: self.selective_logic,
            use_probability: self.use_probability,
            content,
            extra: self.extra,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LoreOrderFile {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub folders: Vec<LoreFolderRecord>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LoreFolderRecord {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub id: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub entry_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub dir: String,
    #[serde(
        default = "default_insert_order",
        deserialize_with = "deserialize_insert_order"
    )]
    pub insert_order: i64,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub always_active: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Map::is_empty"
    )]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct RegexItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub comment: String,
    #[serde(rename = "type", default = "default_regex_type")]
    pub regex_type: String,
    #[serde(default)]
    pub flag: String,
    #[serde(default)]
    pub able_flag: bool,
    #[serde(rename = "in", default)]
    pub in_pattern: String,
    #[serde(rename = "out", default)]
    pub out_pattern: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(test, ts(optional = nullable, type = "Record<string, unknown>"))]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RegexFile {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub comment: String,
    #[serde(
        rename = "type",
        default = "default_regex_type",
        deserialize_with = "deserialize_regex_type"
    )]
    pub regex_type: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub flag: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub able_flag: bool,
    #[serde(
        rename = "in",
        default,
        deserialize_with = "deserialize_null_default"
    )]
    pub in_pattern: String,
    #[serde(
        rename = "out",
        default,
        deserialize_with = "deserialize_null_default"
    )]
    pub out_pattern: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub extra: Map<String, Value>,
}

impl RegexFile {
    pub(crate) fn into_item(self, file_path: String, idx_hint: usize) -> RegexItem {
        RegexItem {
            id: if self.id.is_empty() {
                format!("rx_{:03}", idx_hint + 1)
            } else {
                self.id
            },
            file_path,
            comment: self.comment,
            regex_type: self.regex_type,
            flag: self.flag,
            able_flag: self.able_flag,
            in_pattern: self.in_pattern,
            out_pattern: self.out_pattern,
            extra: self.extra,
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct RegexFileRef<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    pub id: &'a str,
    pub comment: &'a str,
    #[serde(rename = "type")]
    pub regex_type: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub flag: &'a str,
    pub able_flag: bool,
    #[serde(rename = "in")]
    pub in_pattern: &'a str,
    #[serde(rename = "out")]
    pub out_pattern: &'a str,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub extra: &'a Map<String, Value>,
}

impl RegexItem {
    pub(crate) fn as_file_ref(&self) -> RegexFileRef<'_> {
        RegexFileRef {
            id: &self.id,
            comment: &self.comment,
            regex_type: &self.regex_type,
            flag: &self.flag,
            able_flag: self.able_flag,
            in_pattern: &self.in_pattern,
            out_pattern: &self.out_pattern,
            extra: &self.extra,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct SimpleOrderFile {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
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
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub file: String,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct GreetingOrderFile {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub items: Vec<GreetingOrderRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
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
    #[cfg_attr(test, ts(optional = nullable, type = "unknown[]"))]
    pub conditions: Vec<Value>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(test, ts(optional = nullable, type = "Record<string, unknown>"))]
    pub extra: Map<String, Value>,
    #[serde(default)]
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LuaOrderRecord {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub file: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub name: String,
    #[serde(
        default = "default_trigger_event",
        deserialize_with = "deserialize_trigger_event"
    )]
    pub event: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub trigger_id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub low_level_access: bool,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub conditions: Vec<Value>,
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Map::is_empty"
    )]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct LuaOrderFile {
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub triggers: Vec<LuaOrderRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PromptBlockItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub file_path: String,
    #[serde(rename = "type", default = "default_prompt_type")]
    pub block_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub type2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub role2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub inner_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub default_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "number"))]
    pub range_start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "unknown"))]
    pub range_end: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub cache_role: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    #[cfg_attr(test, ts(optional = nullable, type = "Record<string, unknown>"))]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Serialize)]
pub(crate) struct PromptFrontmatterRef<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    pub id: &'a str,
    #[serde(rename = "type")]
    pub block_type: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type2: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role2: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner_format: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range_start: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range_end: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_role: Option<&'a str>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub extra: &'a Map<String, Value>,
}

impl PromptBlockItem {
    pub(crate) fn as_frontmatter_ref(&self) -> PromptFrontmatterRef<'_> {
        PromptFrontmatterRef {
            id: &self.id,
            block_type: &self.block_type,
            type2: self.type2.as_deref(),
            role: self.role.as_deref(),
            role2: self.role2.as_deref(),
            name: self.name.as_deref(),
            inner_format: self.inner_format.as_deref(),
            default_text: self.default_text.as_deref(),
            range_start: self.range_start,
            range_end: self.range_end.as_ref(),
            cache_role: self.cache_role.as_deref(),
            extra: &self.extra,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct PromptFrontmatter {
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "String::is_empty"
    )]
    pub id: String,
    #[serde(
        rename = "type",
        default = "default_prompt_type",
        deserialize_with = "deserialize_prompt_type"
    )]
    pub block_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type2: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role2: Option<String>,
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
    #[serde(
        default,
        deserialize_with = "deserialize_null_default",
        skip_serializing_if = "Map::is_empty"
    )]
    pub extra: Map<String, Value>,
}

impl PromptFrontmatter {
    pub(crate) fn into_item(
        self,
        file_path: String,
        idx_hint: usize,
        text: String,
    ) -> PromptBlockItem {
        PromptBlockItem {
            id: if self.id.is_empty() {
                format!("prompt_{:03}", idx_hint + 1)
            } else {
                self.id
            },
            file_path,
            block_type: self.block_type,
            type2: self.type2,
            role: self.role,
            role2: self.role2,
            name: self.name,
            inner_format: self.inner_format,
            default_text: self.default_text,
            range_start: self.range_start,
            range_end: self.range_end,
            cache_role: self.cache_role,
            text,
            extra: self.extra,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct AssetEntry {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, type = "string[]"))]
    pub aliases: Vec<String>,
    pub path: String,
    pub name: String,
    pub ext: String,
    #[cfg_attr(test, ts(type = "number"))]
    pub size_bytes: u64,
    pub is_icon: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct WorkspaceDocument {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(test, ts(optional, type = "string"))]
    pub scenario: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(test, ts(optional, type = "string"))]
    pub personality: String,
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
    #[cfg_attr(test, ts(type = "unknown[]"))]
    pub trigger_scripts: Vec<Value>,
    pub prompts: Vec<PromptBlockItem>,
    pub assets: Vec<AssetEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "unknown[]"))]
    pub illustration_profiles: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional, type = "Record<string, unknown>"))]
    pub translation_guide: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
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
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct PackReport {
    pub output_path: String,
    pub kind: ArtifactKind,
    #[cfg_attr(test, ts(type = "number"))]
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SaveConflict {
    pub path: String,
    pub baseline: String,
    pub ours: String,
    pub disk: String,
    #[serde(default)]
    pub disk_deleted: bool,
    #[serde(default)]
    pub ours_deleted: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RootTextField {
    Description,
    FirstMessage,
    GlobalNote,
    CreatorNotes,
    ExampleMessage,
    Variables,
    Toggles,
    BackgroundHtml,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkspacePatch {
    SetManifest {
        manifest: WorkspaceManifest,
    },
    SetRootField {
        field: RootTextField,
        value: String,
    },
    SetGreetings {
        greetings: Vec<GreetingItem>,
    },
    UpsertGreeting {
        index: usize,
        item: GreetingItem,
    },
    SetLorebook {
        lorebook: Vec<LorebookItem>,
    },
    UpsertLorebookItem {
        index: usize,
        item: LorebookItem,
    },
    SetLuaTriggers {
        lua_triggers: Vec<LuaTriggerItem>,
    },
    UpsertLuaTrigger {
        index: usize,
        item: LuaTriggerItem,
    },
    SetRegexScripts {
        regex_scripts: Vec<RegexItem>,
    },
    UpsertRegexScript {
        index: usize,
        item: RegexItem,
    },
    SetTriggerScripts {
        #[cfg_attr(test, ts(type = "unknown[]"))]
        trigger_scripts: Vec<Value>,
    },
    SetPrompts {
        prompts: Vec<PromptBlockItem>,
    },
    UpsertPromptBlock {
        index: usize,
        item: PromptBlockItem,
    },
    SetIllustrationProfiles {
        #[serde(default)]
        #[cfg_attr(test, ts(optional = nullable, type = "unknown[]"))]
        illustration_profiles: Option<Vec<Value>>,
    },
    SetTranslationGuide {
        #[serde(default)]
        #[cfg_attr(test, ts(optional = nullable, type = "Record<string, unknown>"))]
        translation_guide: Option<Value>,
    },
}

impl WorkspacePatch {
    pub fn apply(self, doc: &mut WorkspaceDocument) {
        match self {
            WorkspacePatch::SetManifest { manifest } => doc.manifest = manifest,
            WorkspacePatch::SetRootField { field, value } => match field {
                RootTextField::Description => doc.description = value,
                RootTextField::FirstMessage => doc.first_message = value,
                RootTextField::GlobalNote => doc.global_note = value,
                RootTextField::CreatorNotes => doc.creator_notes = value,
                RootTextField::ExampleMessage => doc.example_message = value,
                RootTextField::Variables => doc.variables = value,
                RootTextField::Toggles => doc.toggles = value,
                RootTextField::BackgroundHtml => doc.background_html = value,
            },
            WorkspacePatch::SetGreetings { greetings } => doc.greetings = greetings,
            WorkspacePatch::UpsertGreeting { index, item } => {
                if index < doc.greetings.len() {
                    doc.greetings[index] = item;
                } else {
                    doc.greetings.push(item);
                }
            }
            WorkspacePatch::SetLorebook { lorebook } => doc.lorebook = lorebook,
            WorkspacePatch::UpsertLorebookItem { index, item } => {
                if index < doc.lorebook.len() {
                    doc.lorebook[index] = item;
                } else {
                    doc.lorebook.push(item);
                }
            }
            WorkspacePatch::SetLuaTriggers { lua_triggers } => doc.lua_triggers = lua_triggers,
            WorkspacePatch::UpsertLuaTrigger { index, item } => {
                if index < doc.lua_triggers.len() {
                    doc.lua_triggers[index] = item;
                } else {
                    doc.lua_triggers.push(item);
                }
            }
            WorkspacePatch::SetRegexScripts { regex_scripts } => doc.regex_scripts = regex_scripts,
            WorkspacePatch::UpsertRegexScript { index, item } => {
                if index < doc.regex_scripts.len() {
                    doc.regex_scripts[index] = item;
                } else {
                    doc.regex_scripts.push(item);
                }
            }
            WorkspacePatch::SetTriggerScripts { trigger_scripts } => {
                doc.trigger_scripts = trigger_scripts
            }
            WorkspacePatch::SetPrompts { prompts } => doc.prompts = prompts,
            WorkspacePatch::UpsertPromptBlock { index, item } => {
                if index < doc.prompts.len() {
                    doc.prompts[index] = item;
                } else {
                    doc.prompts.push(item);
                }
            }
            WorkspacePatch::SetIllustrationProfiles {
                illustration_profiles,
            } => doc.illustration_profiles = illustration_profiles,
            WorkspacePatch::SetTranslationGuide { translation_guide } => {
                doc.translation_guide = translation_guide
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncrementalSaveReport {
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    #[serde(default)]
    pub conflicts: Vec<SaveConflict>,
    pub document: WorkspaceDocument,
    #[serde(skip)]
    pub snapshot: BTreeMap<String, Vec<u8>>,
}
