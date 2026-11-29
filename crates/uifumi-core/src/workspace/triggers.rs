use crate::{
    frontmatter::normalize_lf,
    sections::{combine_lua_sections, parse_lua_sections, CodeSection},
    workspace::model::LuaTriggerItem,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub(crate) const LUA_TRIGGER_SLOT_KEY: &str = "__uifumi_lua_trigger__";
const TRIGGER_COMMENT_META_KEY: &str = "__uifumi_trigger_comment__";
const LUA_EXPLICIT_HEADER_KEY: &str = "__uifumi_lua_explicit_header__";
const LUA_RAW_HEADER_KEY: &str = "__uifumi_lua_raw_header__";
const LUA_LEADING_SEP_KEY: &str = "__uifumi_lua_leading_sep__";
const LUA_AFTER_HEADER_SEP_KEY: &str = "__uifumi_lua_after_header_sep__";
const LUA_TRAILING_SEP_KEY: &str = "__uifumi_lua_trailing_sep__";

pub(crate) fn extract_triggers_to_lua_and_skeleton(
    triggers: &[Value],
) -> (Vec<LuaTriggerItem>, Vec<Value>) {
    let mut lua_items: Vec<LuaTriggerItem> = Vec::new();
    let mut skeleton: Vec<Value> = Vec::new();
    let mut has_non_lua = false;

    for (idx, trig) in triggers.iter().enumerate() {
        let Some(obj) = trig.as_object() else {
            has_non_lua = true;
            skeleton.push(trig.clone());
            continue;
        };

        let effects = obj.get("effect").and_then(|v| v.as_array());
        let pure_lua = effects.and_then(|arr| {
            if arr.len() != 1 {
                return None;
            }
            let eff = arr[0].as_object()?;
            let is_lua = eff
                .get("type")
                .and_then(|v| v.as_str())
                .map(|t| t == "triggerlua")
                .unwrap_or(true);
            if !is_lua {
                return None;
            }
            let code = eff.get("code").and_then(|v| v.as_str())?;
            let extra_eff: Map<String, Value> = eff
                .iter()
                .filter(|(k, _)| k.as_str() != "type" && k.as_str() != "code")
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            Some((code.to_string(), extra_eff))
        });

        let Some((code, extra_eff)) = pure_lua else {
            has_non_lua = true;
            skeleton.push(trig.clone());
            continue;
        };

        let trigger_id = format!("trig_{:03}", idx + 1);
        let comment = obj
            .get("comment")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let event = obj
            .get("type")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("start")
            .to_string();
        let low_level_access = obj
            .get("lowLevelAccess")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let conditions = obj
            .get("conditions")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();

        let mut extra = Map::new();
        for (k, v) in obj {
            if !matches!(
                k.as_str(),
                "comment" | "type" | "lowLevelAccess" | "conditions" | "effect"
            ) {
                extra.insert(k.clone(), v.clone());
            }
        }
        if !extra_eff.is_empty() {
            extra.insert("__uifumi_effect_extra__".into(), Value::Object(extra_eff));
        }

        let sections = parse_lua_sections(&code);
        if sections.is_empty() {
            let display_name = if !comment.is_empty() {
                comment.clone()
            } else {
                format!("{event}_{}", idx + 1)
            };
            let mut item_extra = extra;
            if comment != display_name {
                item_extra.insert(TRIGGER_COMMENT_META_KEY.into(), Value::String(comment));
            }
            lua_items.push(LuaTriggerItem {
                id: format!("{trigger_id}_s1"),
                file_path: String::new(),
                name: display_name,
                event,
                trigger_id: trigger_id.clone(),
                low_level_access,
                conditions,
                extra: item_extra,
                content: normalize_lf(&code),
            });
        } else {
            let multi = sections.len() > 1;
            for (s_idx, sec) in sections.into_iter().enumerate() {
                let mut item_extra = if s_idx == 0 {
                    extra.clone()
                } else {
                    Map::new()
                };
                if sec.explicit_header {
                    item_extra.insert(LUA_EXPLICIT_HEADER_KEY.into(), Value::Bool(true));
                }
                if let Some(rh) = sec.raw_header {
                    item_extra.insert(LUA_RAW_HEADER_KEY.into(), Value::String(rh));
                }
                if let Some(ls) = sec.leading_sep {
                    item_extra.insert(LUA_LEADING_SEP_KEY.into(), Value::String(ls));
                }
                if let Some(as_) = sec.after_header_sep {
                    item_extra.insert(LUA_AFTER_HEADER_SEP_KEY.into(), Value::String(as_));
                }
                if let Some(ts) = sec.trailing_sep {
                    item_extra.insert(LUA_TRAILING_SEP_KEY.into(), Value::String(ts));
                }
                let display_name = if !multi && sec.name == "main" && !sec.explicit_header {
                    if !comment.is_empty() {
                        comment.clone()
                    } else if idx == 0 {
                        "main".to_string()
                    } else {
                        format!("{event}_{}", idx + 1)
                    }
                } else {
                    sec.name
                };
                if s_idx == 0 && (multi || comment != display_name) {
                    item_extra.insert(
                        TRIGGER_COMMENT_META_KEY.into(),
                        Value::String(comment.clone()),
                    );
                }
                lua_items.push(LuaTriggerItem {
                    id: format!("{trigger_id}_s{}", s_idx + 1),
                    file_path: String::new(),
                    name: display_name,
                    event: event.clone(),
                    trigger_id: trigger_id.clone(),
                    low_level_access,
                    conditions: if s_idx == 0 {
                        conditions.clone()
                    } else {
                        Vec::new()
                    },
                    extra: item_extra,
                    content: sec.content,
                });
            }
        }

        skeleton.push(json!({ LUA_TRIGGER_SLOT_KEY: trigger_id }));
    }

    if !has_non_lua {
        skeleton.clear();
    }
    (lua_items, skeleton)
}

pub fn rebuild_triggers(lua_triggers: &[LuaTriggerItem], skeleton: &[Value]) -> Vec<Value> {
    let mut group_order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&LuaTriggerItem>> = HashMap::new();

    for (idx, item) in lua_triggers.iter().enumerate() {
        let tid = if !item.trigger_id.is_empty() {
            item.trigger_id.clone()
        } else if !item.id.is_empty() {
            item.id.clone()
        } else {
            format!("trig_new_{:03}", idx + 1)
        };
        if !groups.contains_key(&tid) {
            group_order.push(tid.clone());
        }
        groups.entry(tid).or_default().push(item);
    }

    let build_group_val = |items: &[&LuaTriggerItem]| -> Value {
        let first = items[0];
        let first_explicit = first
            .extra
            .get(LUA_EXPLICIT_HEADER_KEY)
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let first_has_outer_sep = first.extra.contains_key(LUA_LEADING_SEP_KEY)
            || first.extra.contains_key(LUA_TRAILING_SEP_KEY);
        let combined_code = if items.len() == 1 && !first_explicit && !first_has_outer_sep {
            first.content.clone()
        } else {
            let secs: Vec<CodeSection> = items
                .iter()
                .enumerate()
                .map(|(i, it)| {
                    let explicit = it
                        .extra
                        .get(LUA_EXPLICIT_HEADER_KEY)
                        .and_then(|v| v.as_bool())
                        .unwrap_or(i > 0 || it.name != "main");
                    CodeSection {
                        name: it.name.clone(),
                        content: it.content.clone(),
                        explicit_header: explicit,
                        raw_header: it
                            .extra
                            .get(LUA_RAW_HEADER_KEY)
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                        leading_sep: it
                            .extra
                            .get(LUA_LEADING_SEP_KEY)
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                        after_header_sep: it
                            .extra
                            .get(LUA_AFTER_HEADER_SEP_KEY)
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                        trailing_sep: it
                            .extra
                            .get(LUA_TRAILING_SEP_KEY)
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string()),
                    }
                })
                .collect();
            combine_lua_sections(&secs)
        };

        let mut map = Map::new();
        let mut eff_extra = Map::new();
        let mut explicit_comment: Option<String> = None;

        for (k, v) in &first.extra {
            if k == TRIGGER_COMMENT_META_KEY {
                explicit_comment = v.as_str().map(|s| s.to_string());
            } else if k == "__uifumi_effect_extra__" {
                if let Some(obj) = v.as_object() {
                    eff_extra = obj.clone();
                }
            } else if matches!(
                k.as_str(),
                LUA_EXPLICIT_HEADER_KEY
                    | LUA_RAW_HEADER_KEY
                    | LUA_LEADING_SEP_KEY
                    | LUA_AFTER_HEADER_SEP_KEY
                    | LUA_TRAILING_SEP_KEY
            ) {
                continue;
            } else {
                map.insert(k.clone(), v.clone());
            }
        }

        let comment = explicit_comment.unwrap_or_else(|| {
            if first.name == "main" {
                String::new()
            } else {
                first.name.clone()
            }
        });
        let event = if first.event.is_empty() {
            "start".to_string()
        } else {
            first.event.clone()
        };

        let mut eff_obj = eff_extra;
        eff_obj.insert("type".into(), Value::String("triggerlua".into()));
        eff_obj.insert("code".into(), Value::String(combined_code));

        map.insert("comment".into(), Value::String(comment));
        map.insert("type".into(), Value::String(event));
        map.insert("conditions".into(), Value::Array(first.conditions.clone()));
        map.insert("effect".into(), Value::Array(vec![Value::Object(eff_obj)]));
        map.insert("lowLevelAccess".into(), Value::Bool(first.low_level_access));
        Value::Object(map)
    };

    let mut out = Vec::new();
    let mut emitted: HashSet<String> = HashSet::new();

    for slot in skeleton {
        if let Some(tid) = slot
            .as_object()
            .and_then(|o| o.get(LUA_TRIGGER_SLOT_KEY))
            .and_then(|v| v.as_str())
        {
            if let Some(items) = groups.get(tid) {
                out.push(build_group_val(items));
                emitted.insert(tid.to_string());
            }
        } else {
            out.push(slot.clone());
        }
    }

    for tid in group_order {
        if emitted.insert(tid.clone()) {
            if let Some(items) = groups.get(&tid) {
                out.push(build_group_val(items));
            }
        }
    }

    out
}
