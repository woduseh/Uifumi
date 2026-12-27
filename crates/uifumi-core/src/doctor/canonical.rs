//! Semantic comparisons across Risu representations. Keep raw archive data
//! independent of workspace mappers and of the bytes produced by the packer.
use crate::{
    codec_charx::{ccv3_lore_to_risu, normalize_regex_entry},
    codec_risup::RisupArchive,
    frontmatter::normalize_lf,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

fn normalize_json_lf(val: &Value) -> Value {
    match val {
        Value::String(s) if s.contains('\r') => Value::String(normalize_lf(s)),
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

fn normalize_lore_entry(entry: &mut Value) {
    if let Some(obj) = entry.as_object_mut() {
        for field in ["key", "secondkey"] {
            if let Some(Value::Array(arr)) = obj.get(field) {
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
}

pub(super) fn module_envelope(raw: &Value) -> Value {
    let Some(fields) = raw.as_object().filter(|obj| obj.contains_key("module")) else {
        return Value::Null;
    };
    Value::Object(
        fields
            .iter()
            .filter(|(key, _)| key.as_str() != "module")
            .map(|(key, v)| (key.clone(), normalize_json_lf(v)))
            .collect(),
    )
}

pub(super) fn module(raw: &Value) -> Value {
    let mut body = match normalize_json_lf(raw.get("module").unwrap_or(raw)) {
        Value::Object(obj) => obj,
        _ => Map::new(),
    };
    if let Some(Value::Array(lore)) = body.get_mut("lorebook") {
        lore.iter_mut().for_each(normalize_lore_entry);
    }
    if let Some(Value::Array(rules)) = body.get_mut("regex") {
        rules.iter_mut().for_each(normalize_regex_entry);
    }
    Value::Object(body)
}

pub(super) fn charx(
    raw_card: &Value,
    raw_module_json: Option<&Value>,
    x_meta: &BTreeMap<String, Value>,
    compare_module_identity: bool,
) -> Value {
    let mut card = normalize_json_lf(raw_card);
    let mut clean_mod = match raw_module_json.map(module) {
        Some(Value::Object(fields)) => fields,
        _ => Map::new(),
    };
    let data = &card["data"];
    let risu_ext = &data["extensions"]["risuai"];
    let lore = match clean_mod.remove("lorebook") {
        Some(Value::Array(entries)) => entries,
        _ => data["character_book"]["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entry| {
                let mut lore = ccv3_lore_to_risu(entry);
                normalize_lore_entry(&mut lore);
                lore
            })
            .collect(),
    };
    let regex = match clean_mod.remove("regex") {
        Some(Value::Array(rules)) => rules,
        _ => {
            let mut rules = risu_ext["customScripts"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            rules.iter_mut().for_each(normalize_regex_entry);
            rules
        }
    };
    let triggers = match clean_mod.remove("trigger") {
        Some(Value::Array(items)) => items,
        _ => risu_ext["triggerscript"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    };
    let effective_lla = risu_ext
        .get("lowLevelAccess")
        .and_then(|v| v.as_bool())
        .or_else(|| clean_mod.get("lowLevelAccess").and_then(|v| v.as_bool()));

    if let Some(d) = card.get_mut("data").and_then(|v| v.as_object_mut()) {
        if let Some(book) = d.get_mut("character_book").and_then(Value::as_object_mut) {
            book.remove("entries");
            if book.is_empty() {
                d.remove("character_book");
            }
        }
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

    clean_mod.remove("lowLevelAccess");
    if !compare_module_identity {
        clean_mod.remove("id");
        clean_mod.remove("name");
        clean_mod.remove("description");
    }
    Value::Object(Map::from_iter([
        ("card".into(), card),
        ("lorebook".into(), Value::Array(lore)),
        ("regex".into(), Value::Array(regex)),
        ("trigger".into(), Value::Array(triggers)),
        ("module_extras".into(), Value::Object(clean_mod)),
        (
            "x_meta".into(),
            Value::Object(Map::from_iter(x_meta.clone())),
        ),
    ]))
}

pub(super) fn risup(archive: &RisupArchive) -> Value {
    let mut preset = normalize_json_lf(&archive.preset);
    if let Some(obj) = preset.as_object_mut() {
        if let Some(Value::Array(rules)) = obj.get_mut("regex") {
            rules.iter_mut().for_each(normalize_regex_entry);
        }
        if let Some(Value::String(s)) = obj.get("promptTemplate") {
            if let Ok(parsed) = serde_json::from_str::<Vec<Value>>(s) {
                obj.insert("promptTemplate".into(), Value::Array(parsed));
            }
        }
    }
    Value::Object(Map::from_iter([
        (
            "compression".into(),
            Value::String(format!("{:?}", archive.compression_mode)),
        ),
        (
            "envelope".into(),
            Value::Object(archive.envelope_extras.clone()),
        ),
        ("preset".into(), preset),
    ]))
}
