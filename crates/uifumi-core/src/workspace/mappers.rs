use crate::{
    codec_charx::{normalize_regex_entry, normalize_regex_type},
    workspace::model::{LorebookItem, PromptBlockItem, RegexItem},
};
use serde_json::{json, Map, Value};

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

pub(crate) fn parse_risu_lore_entries(raw_entries: &[Value]) -> Vec<LorebookItem> {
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

pub(crate) fn extract_lore_roundtrip_hints(
    items: &mut [LorebookItem],
) -> std::collections::BTreeMap<String, std::collections::BTreeSet<String>> {
    let mut out = std::collections::BTreeMap::new();
    for item in items {
        let mut hints = std::collections::BTreeSet::new();
        for (raw_key, hint_name) in [
            ("__uifumi_empty_id__", "empty_id"),
            ("__uifumi_null_insertorder__", "null_insertorder"),
            ("__uifumi_ccv3_id_str__", "ccv3_id_str"),
        ] {
            if item.extra.remove(raw_key).is_some() {
                hints.insert(hint_name.to_string());
            }
        }
        if !hints.is_empty() && !item.id.is_empty() {
            out.insert(item.id.clone(), hints);
        }
    }
    out
}

pub(crate) fn lore_item_to_risu_value_with_hints(
    item: &LorebookItem,
    hints: Option<&std::collections::BTreeSet<String>>,
) -> Value {
    let mut map = item.extra.clone();
    let had_empty_id = map.remove("__uifumi_empty_id__").is_some()
        || hints.is_some_and(|h| h.contains("empty_id"));
    let had_null_insertorder = map.remove("__uifumi_null_insertorder__").is_some()
        || hints.is_some_and(|h| h.contains("null_insertorder"));
    map.remove("__uifumi_ccv3_id_str__");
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

pub(crate) fn parse_regex_entries(raw: &[Value]) -> Vec<RegexItem> {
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

pub(crate) fn regex_item_to_value(item: &RegexItem) -> Value {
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

pub(crate) fn parse_prompt_blocks(raw: &[Value]) -> Vec<PromptBlockItem> {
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
                "role2",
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
                role2: obj
                    .get("role2")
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

pub(crate) fn prompt_block_to_value(item: &PromptBlockItem) -> Value {
    let mut map = item.extra.clone();
    map.insert("type".into(), Value::String(item.block_type.clone()));
    if let Some(ref v) = item.type2 {
        map.insert("type2".into(), Value::String(v.clone()));
    }
    if let Some(ref v) = item.role {
        map.insert("role".into(), Value::String(v.clone()));
    }
    if let Some(ref v) = item.role2 {
        map.insert("role2".into(), Value::String(v.clone()));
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
