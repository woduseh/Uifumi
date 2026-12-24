use super::{is_display_event, lua_val_to_string, LuaChatMessage, LuaHostState};
use crate::simulate::{
    cbs_eval::{eval_cbs_text_with_env, CbsEnv},
    estimate_tokens,
};
use mlua::{
    serde::SerializeOptions, AppDataRef, AppDataRefMut, Lua, LuaSerdeExt, MultiValue, Table,
    Value as LuaValue,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering,
};

const MAX_LUA_LOGS: usize = 1_000;
const MAX_LUA_LOG_BYTES: usize = 4 * 1024 * 1024;
const MAX_LUA_VARS: usize = 16_384;
const MAX_LUA_VAR_BYTES: usize = 32 * 1024 * 1024;
const MAX_LUA_MESSAGES: usize = 10_000;
const MAX_LUA_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_READABLE_LORE_BOOKS: usize = 512;
const MAX_LOCAL_LORE_BOOKS: usize = 256;
const LOCAL_LORE_VAR_KEY: &str = "__uimori_local_lore";

pub(super) fn state_ref(lua: &Lua) -> mlua::Result<AppDataRef<'_, LuaHostState>> {
    let r = lua
        .app_data_ref::<LuaHostState>()
        .ok_or_else(|| mlua::Error::RuntimeError("LuaHostState가 초기화되지 않았습니다.".into()))?;
    if r.aborted.load(Ordering::Relaxed) {
        return Err(mlua::Error::RuntimeError(
            "Lua 실행 제한을 초과하여 중단되었습니다.".into(),
        ));
    }
    Ok(r)
}

pub(super) fn state_mut(lua: &Lua) -> mlua::Result<AppDataRefMut<'_, LuaHostState>> {
    let r = lua
        .app_data_mut::<LuaHostState>()
        .ok_or_else(|| mlua::Error::RuntimeError("LuaHostState가 초기화되지 않았습니다.".into()))?;
    if r.aborted.load(Ordering::Relaxed) {
        return Err(mlua::Error::RuntimeError(
            "Lua 실행 제한을 초과하여 중단되었습니다.".into(),
        ));
    }
    Ok(r)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalLoreEntry {
    comment: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    always_active: bool,
    #[serde(default)]
    insert_order: Option<i64>,
    #[serde(default)]
    use_regex: bool,
}

#[derive(Debug, Clone)]
struct ReadableLoreBook {
    comment: String,
    key: String,
    secondkey: String,
    content: String,
    insertorder: i64,
    always_active: bool,
    selective: bool,
    use_regex: bool,
    mode: String,
}

fn push_bounded_log(st: &mut LuaHostState, entry: String) -> mlua::Result<()> {
    // Keep memory bounded while never crashing verbose scripts when log capture reaches its cap.
    if st.logs.len() >= MAX_LUA_LOGS {
        return Ok(());
    }
    let used: usize = st.logs.iter().map(String::len).sum();
    if used.saturating_add(entry.len()) > MAX_LUA_LOG_BYTES {
        return Ok(());
    }
    st.logs.push(entry);
    Ok(())
}

fn set_bounded_var(st: &mut LuaHostState, key: String, val: String) -> mlua::Result<()> {
    if !st.vars.contains_key(&key) && st.vars.len() >= MAX_LUA_VARS {
        return Err(mlua::Error::RuntimeError(
            "Lua 변수 개수 한도(16,384개)를 초과했습니다.".into(),
        ));
    }
    let prev_bytes = st
        .vars
        .get(&key)
        .map(|v| key.len() + v.len())
        .unwrap_or(0);
    let cur_total: usize = st.vars.iter().map(|(k, v)| k.len() + v.len()).sum();
    let next_total = cur_total
        .saturating_sub(prev_bytes)
        .saturating_add(key.len())
        .saturating_add(val.len());
    if next_total > MAX_LUA_VAR_BYTES {
        return Err(mlua::Error::RuntimeError(
            "Lua 변수 총 용량 한도(32 MiB)를 초과했습니다.".into(),
        ));
    }
    st.vars.insert(key, val);
    Ok(())
}

fn check_message_budget(st: &LuaHostState, replace_idx: Option<usize>, next_len: usize) -> mlua::Result<()> {
    if replace_idx.is_none() && st.messages.len() >= MAX_LUA_MESSAGES {
        return Err(mlua::Error::RuntimeError(
            "Lua 채팅 메시지 개수 한도(10,000건)를 초과했습니다.".into(),
        ));
    }
    let prev_len = replace_idx
        .and_then(|i| st.messages.get(i))
        .map(|m| m.data.len())
        .unwrap_or(0);
    let cur_total: usize = st.messages.iter().map(|m| m.data.len()).sum();
    if cur_total.saturating_sub(prev_len).saturating_add(next_len) > MAX_LUA_MESSAGE_BYTES {
        return Err(mlua::Error::RuntimeError(
            "Lua 채팅 메시지 총 용량 한도(64 MiB)를 초과했습니다.".into(),
        ));
    }
    Ok(())
}

fn expose_lua_message(lua: &Lua, msg: &LuaChatMessage) -> mlua::Result<Table> {
    let tbl = lua.create_table()?;
    tbl.set("role", msg.role.as_str())?;
    tbl.set("data", msg.data.as_str())?;
    if let Some(ref id) = msg.id {
        tbl.set("id", id.as_str())?;
        tbl.set("chatId", id.as_str())?;
    }
    if let Some(time) = msg.time {
        tbl.set("time", time)?;
    }
    Ok(tbl)
}

fn ensure_chat_writable(st: &LuaHostState) -> mlua::Result<()> {
    if is_display_event(&st.event) {
        return Err(mlua::Error::RuntimeError(
            "display 이벤트에서는 채팅을 수정할 수 없습니다.".into(),
        ));
    }
    Ok(())
}

fn ensure_interaction_allowed(st: &LuaHostState) -> mlua::Result<()> {
    if is_display_event(&st.event) {
        return Err(mlua::Error::RuntimeError(
            "display 이벤트에서는 상호작용 또는 상태 변경 API를 호출할 수 없습니다.".into(),
        ));
    }
    Ok(())
}

fn resolve_chat_index(len: usize, idx: i64) -> Option<usize> {
    let len_i64 = len as i64;
    let resolved = if idx < 0 { len_i64 + idx } else { idx };
    (resolved >= 0 && resolved < len_i64).then_some(resolved as usize)
}

fn resolve_clamped_chat_pos(len: usize, idx: i64) -> usize {
    let len_i64 = len as i64;
    let resolved = if idx < 0 { len_i64 + idx } else { idx };
    resolved.clamp(0, len_i64) as usize
}

fn eval_host_cbs(st: &mut LuaHostState, text: &str) -> String {
    let active_fm = st
        .active_greeting
        .as_deref()
        .unwrap_or(st.first_message.as_str());
    eval_cbs_text_with_env(
        text,
        CbsEnv {
            char_desc: &st.description,
            first_message: active_fm,
            global_note: &st.global_note,
            personality: &st.personality,
            scenario: &st.scenario,
            persona: &st.persona,
            jailbreak: &st.jailbreak,
            jailbreak_toggle: st.jailbreak_toggle,
            fm_index: st.fm_index,
            asset_names: &st.asset_names,
            default_vars: &st.default_vars,
            ..CbsEnv::new(&st.char_name, &st.user_name, &mut st.simulation)
        },
        &mut st.vars,
        &mut Default::default(),
        &st.toggles,
    )
}

fn parse_local_lore_entries(raw: Option<&String>) -> Vec<LocalLoreEntry> {
    raw.and_then(|s| serde_json::from_str::<Vec<LocalLoreEntry>>(s).ok())
        .unwrap_or_default()
}

pub(crate) fn parse_local_lorebook_items(
    raw: Option<&String>,
) -> Vec<crate::workspace::LorebookItem> {
    parse_local_lore_entries(raw)
        .into_iter()
        .enumerate()
        .map(|(idx, local)| crate::workspace::LorebookItem {
            id: format!("local_lore_{idx}"),
            file_path: format!("local:{}", local.comment),
            comment: local.comment,
            keys: local.key,
            content: local.content,
            insert_order: local.insert_order.unwrap_or(100),
            always_active: local.always_active,
            use_regex: local.use_regex,
            mode: if local.always_active {
                "constant".into()
            } else {
                "normal".into()
            },
            probability: 100,
            enabled: Some(true),
            ..Default::default()
        })
        .collect()
}

fn collect_readable_lore(st: &LuaHostState) -> Vec<ReadableLoreBook> {
    let mut merged: Vec<ReadableLoreBook> = st
        .lorebook
        .iter()
        .filter(|l| l.mode != "folder" && l.enabled != Some(false))
        .map(|l| ReadableLoreBook {
            comment: l.comment.clone(),
            key: l.keys.clone(),
            secondkey: l.secondary_keys.clone(),
            content: l.content.clone(),
            insertorder: l.insert_order,
            always_active: l.always_active || l.mode == "constant",
            selective: l.selective,
            use_regex: l.use_regex,
            mode: l.mode.clone(),
        })
        .collect();
    for local in parse_local_lore_entries(st.vars.get(LOCAL_LORE_VAR_KEY)) {
        let next = ReadableLoreBook {
            comment: local.comment,
            key: local.key,
            secondkey: String::new(),
            content: local.content,
            insertorder: local.insert_order.unwrap_or(100),
            always_active: local.always_active,
            selective: false,
            use_regex: local.use_regex,
            mode: if local.always_active {
                "constant".into()
            } else {
                "normal".into()
            },
        };
        if let Some(existing) = merged.iter_mut().find(|item| item.comment == next.comment) {
            *existing = next;
        } else {
            merged.push(next);
        }
    }
    merged
}

fn lore_book_to_lua_table(lua: &Lua, book: &ReadableLoreBook, evaluated_content: &str) -> mlua::Result<Table> {
    let tbl = lua.create_table()?;
    tbl.set("comment", book.comment.as_str())?;
    tbl.set("key", book.key.as_str())?;
    tbl.set("secondkey", book.secondkey.as_str())?;
    tbl.set("content", evaluated_content)?;
    tbl.set("insertorder", book.insertorder)?;
    tbl.set("alwaysActive", book.always_active)?;
    tbl.set("selective", book.selective)?;
    tbl.set("useRegex", book.use_regex)?;
    tbl.set("mode", book.mode.as_str())?;
    Ok(tbl)
}

pub(super) fn register_risu_host_api(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();

    let json_tbl = lua.create_table()?;
    json_tbl.set(
        "encode",
        lua.create_function(|lua, val: LuaValue| {
            let jv: JsonValue = lua.from_value(val)?;
            serde_json::to_string(&jv).map_err(mlua::Error::external)
        })?,
    )?;
    json_tbl.set(
        "decode",
        lua.create_function(|lua, text: String| {
            let jv: JsonValue = serde_json::from_str(&text).map_err(mlua::Error::external)?;
            // Map JSON null to Lua nil instead of truthy lightuserdata null.
            let opts = SerializeOptions::new()
                .serialize_none_to_null(false)
                .serialize_unit_to_null(false);
            lua.to_value_with(&jv, opts)
        })?,
    )?;
    globals.set("json", json_tbl)?;

    globals.set(
        "getChatVar",
        lua.create_function(|lua, (_id, key): (LuaValue, String)| {
            let g = state_ref(lua)?;
            Ok(g.vars
                .get(&key)
                .or_else(|| g.default_vars.get(&key))
                .cloned()
                .unwrap_or_else(|| "null".to_string()))
        })?,
    )?;
    globals.set(
        "setChatVar",
        lua.create_function(|lua, (_id, key, val): (LuaValue, String, LuaValue)| {
            let mut g = state_mut(lua)?;
            if matches!(val, LuaValue::Nil) {
                g.vars.remove(&key);
                return Ok(());
            }
            set_bounded_var(&mut g, key, lua_val_to_string(&val))
        })?,
    )?;
    globals.set(
        "setChatVarChanged",
        lua.create_function(|lua, (_id, key, val): (LuaValue, String, LuaValue)| {
            let mut g = state_mut(lua)?;
            if matches!(val, LuaValue::Nil) {
                return if g.vars.remove(&key).is_some() {
                    Ok(LuaValue::Boolean(true))
                } else {
                    Ok(LuaValue::Nil)
                };
            }
            let next = lua_val_to_string(&val);
            let current = g
                .vars
                .get(&key)
                .or_else(|| g.default_vars.get(&key))
                .map(|s| s.as_str());
            if current == Some(next.as_str()) {
                return Ok(LuaValue::Nil);
            }
            set_bounded_var(&mut g, key, next)?;
            Ok(LuaValue::Boolean(true))
        })?,
    )?;
    globals.set(
        "getGlobalVar",
        lua.create_function(|lua, (_id, key): (LuaValue, String)| {
            let g = state_ref(lua)?;
            if let Some(stripped) = key.strip_prefix("toggle_") {
                if let Some(v) = g.toggles.get(stripped) {
                    return Ok(v.clone());
                }
            }
            Ok(g.vars
                .get(&key)
                .cloned()
                .unwrap_or_else(|| "null".to_string()))
        })?,
    )?;
    globals.set(
        "cbs",
        lua.create_function(|lua, text: String| {
            let mut guard = state_mut(lua)?;
            Ok(eval_host_cbs(&mut guard, &text))
        })?,
    )?;

    globals.set(
        "getName",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.char_name.clone()))?,
    )?;
    globals.set(
        "getPersonaName",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.user_name.clone()))?,
    )?;
    globals.set(
        "getPersonaDescription",
        lua.create_function(|lua, _id: LuaValue| {
            let mut g = state_mut(lua)?;
            let raw = g.persona.clone();
            Ok(eval_host_cbs(&mut g, &raw))
        })?,
    )?;
    globals.set(
        "getDescription",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.description.clone()))?,
    )?;
    globals.set(
        "getCharacterFirstMessage",
        lua.create_function(|lua, (_id, index): (LuaValue, Option<LuaValue>)| {
            let g = state_ref(lua)?;
            match index {
                None | Some(LuaValue::Nil) => Ok(g.first_message.clone()),
                Some(LuaValue::Integer(n)) => {
                    if n == -1 {
                        Ok(g.first_message.clone())
                    } else if n < 0 {
                        Ok(String::new())
                    } else {
                        Ok(g.alternate_greetings
                            .get(n as usize)
                            .cloned()
                            .unwrap_or_default())
                    }
                }
                Some(LuaValue::Number(f)) => {
                    if !f.is_finite() {
                        return Ok(String::new());
                    }
                    if f == -1.0 {
                        return Ok(g.first_message.clone());
                    }
                    if f < 0.0 {
                        return Ok(String::new());
                    }
                    Ok(g.alternate_greetings
                        .get(f.floor() as usize)
                        .cloned()
                        .unwrap_or_default())
                }
                _ => Ok(String::new()),
            }
        })?,
    )?;
    globals.set(
        "getBackgroundEmbedding",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.background_html.clone()))?,
    )?;
    globals.set(
        "getAuthorsNote",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.global_note.clone()))?,
    )?;

    globals.set(
        "getLoreBooks",
        lua.create_function(|lua, (_id, search): (LuaValue, Option<String>)| {
            let arr = lua.create_table()?;
            let Some(target) = search else {
                return Ok(arr);
            };
            let mut g = state_mut(lua)?;
            let books = collect_readable_lore(&g);
            let mut out_idx = 1usize;
            for book in books {
                if book.comment != target {
                    continue;
                }
                let evaluated = eval_host_cbs(&mut g, &book.content);
                arr.set(out_idx, lore_book_to_lua_table(lua, &book, &evaluated)?)?;
                out_idx += 1;
            }
            Ok(arr)
        })?,
    )?;
    globals.set(
        "__uifumi_loadLoreBooks",
        lua.create_function(|lua, (_id, _reserve): (LuaValue, Option<i64>)| {
            let arr = lua.create_table()?;
            let mut g = state_mut(lua)?;
            let books = collect_readable_lore(&g);
            for (idx, book) in books.into_iter().take(MAX_READABLE_LORE_BOOKS).enumerate() {
                let evaluated = eval_host_cbs(&mut g, &book.content);
                arr.set(idx + 1, lore_book_to_lua_table(lua, &book, &evaluated)?)?;
            }
            Ok(arr)
        })?,
    )?;
    globals.set(
        "__uifumi_upsertLocalLoreBook",
        lua.create_function(
            |lua, (_id, name_val, content_val, options): (LuaValue, LuaValue, LuaValue, Option<Table>)| {
                let mut g = state_mut(lua)?;
                ensure_interaction_allowed(&g)?;
                let raw_name = if matches!(name_val, LuaValue::Nil) {
                    String::new()
                } else {
                    lua_val_to_string(&name_val)
                };
                let name: String = raw_name.trim().chars().take(200).collect();
                if name.is_empty() {
                    return Ok(false);
                }
                let raw_content = if matches!(content_val, LuaValue::Nil) {
                    String::new()
                } else {
                    lua_val_to_string(&content_val)
                };
                let content: String = raw_content.chars().take(20_000).collect();
                let mut key = name.clone();
                let mut always_active = false;
                let mut insert_order = None;
                let mut use_regex = false;
                if let Some(opts) = options {
                    if let Ok(keys_tbl) = opts.get::<Table>("keys") {
                        let mut parts = Vec::new();
                        for val in keys_tbl.sequence_values::<LuaValue>().flatten() {
                            parts.push(lua_val_to_string(&val));
                        }
                        key = parts.join(", ");
                    } else if let Ok(k) = opts.get::<String>("key") {
                        key = k;
                    }
                    always_active = opts.get::<bool>("alwaysActive").unwrap_or(false)
                        || opts.get::<bool>("constant").unwrap_or(false);
                    insert_order = opts
                        .get::<i64>("insertOrder")
                        .or_else(|_| opts.get::<i64>("insertorder"))
                        .ok();
                    use_regex = opts.get::<bool>("useRegex").unwrap_or(false);
                }
                let mut list = parse_local_lore_entries(g.vars.get(LOCAL_LORE_VAR_KEY));
                let next_entry = LocalLoreEntry {
                    comment: name.clone(),
                    key,
                    content,
                    always_active,
                    insert_order,
                    use_regex,
                };
                if let Some(existing) = list.iter_mut().find(|item| item.comment == name) {
                    *existing = next_entry;
                } else {
                    list.push(next_entry);
                }
                if list.len() > MAX_LOCAL_LORE_BOOKS {
                    let drop_count = list.len() - MAX_LOCAL_LORE_BOOKS;
                    list.drain(0..drop_count);
                }
                let serialized = serde_json::to_string(&list).unwrap_or_else(|_| json!([]).to_string());
                set_bounded_var(&mut g, LOCAL_LORE_VAR_KEY.to_string(), serialized)?;
                Ok(true)
            },
        )?,
    )?;

    globals.set(
        "getChatLength",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.messages.len() as i64))?,
    )?;
    globals.set(
        "getChat",
        lua.create_function(|lua, (_id, idx): (LuaValue, i64)| {
            let g = state_ref(lua)?;
            let Some(pos) = resolve_chat_index(g.messages.len(), idx) else {
                return Ok(LuaValue::Nil);
            };
            Ok(LuaValue::Table(expose_lua_message(lua, &g.messages[pos])?))
        })?,
    )?;
    globals.set(
        "getChatData",
        lua.create_function(|lua, (_id, idx): (LuaValue, i64)| {
            let g = state_ref(lua)?;
            Ok(resolve_chat_index(g.messages.len(), idx)
                .map(|pos| g.messages[pos].data.clone())
                .unwrap_or_default())
        })?,
    )?;
    globals.set(
        "getChatRole",
        lua.create_function(|lua, (_id, idx): (LuaValue, i64)| {
            let g = state_ref(lua)?;
            Ok(resolve_chat_index(g.messages.len(), idx)
                .map(|pos| g.messages[pos].role.clone())
                .unwrap_or_default())
        })?,
    )?;
    globals.set(
        "getFullChat",
        lua.create_function(|lua, _id: LuaValue| {
            let g = state_ref(lua)?;
            let arr = lua.create_table()?;
            for (i, msg) in g.messages.iter().enumerate() {
                arr.set(i + 1, expose_lua_message(lua, msg)?)?;
            }
            Ok(arr)
        })?,
    )?;
    globals.set(
        "getRecentChats",
        lua.create_function(|lua, (_id, count): (LuaValue, Option<i64>)| {
            let g = state_ref(lua)?;
            let n = count.unwrap_or(0).max(0) as usize;
            let start = g.messages.len().saturating_sub(n);
            let arr = lua.create_table()?;
            for (i, msg) in g.messages[start..].iter().enumerate() {
                arr.set(i + 1, expose_lua_message(lua, msg)?)?;
            }
            Ok(arr)
        })?,
    )?;
    globals.set(
        "getUserLastMessage",
        lua.create_function(|lua, _id: LuaValue| {
            let g = state_ref(lua)?;
            Ok(g.messages
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .map(|m| m.data.clone())
                .unwrap_or_default())
        })?,
    )?;
    globals.set(
        "getCharacterLastMessage",
        lua.create_function(|lua, _id: LuaValue| {
            let g = state_ref(lua)?;
            Ok(g.messages
                .iter()
                .rev()
                .find(|m| m.role == "char")
                .map(|m| m.data.clone())
                .unwrap_or_else(|| {
                    g.active_greeting
                        .clone()
                        .unwrap_or_else(|| g.first_message.clone())
                }))
        })?,
    )?;
    globals.set(
        "addChat",
        lua.create_function(|lua, (_id, role, data): (LuaValue, String, Option<String>)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            let data = data.unwrap_or_default();
            check_message_budget(&g, None, data.len())?;
            let norm_role = if role == "user" { "user" } else { "char" };
            g.messages.push(LuaChatMessage {
                role: norm_role.into(),
                data,
                id: None,
                time: None,
            });
            Ok(())
        })?,
    )?;
    globals.set(
        "setChat",
        lua.create_function(|lua, (_id, idx, data): (LuaValue, i64, Option<String>)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            let data = data.unwrap_or_default();
            if let Some(pos) = resolve_chat_index(g.messages.len(), idx) {
                check_message_budget(&g, Some(pos), data.len())?;
                g.messages[pos].data = data;
            }
            Ok(())
        })?,
    )?;
    globals.set(
        "setChatRole",
        lua.create_function(|lua, (_id, idx, role): (LuaValue, i64, String)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            if let Some(pos) = resolve_chat_index(g.messages.len(), idx) {
                g.messages[pos].role = if role == "user" { "user".into() } else { "char".into() };
            }
            Ok(())
        })?,
    )?;
    globals.set(
        "insertChat",
        lua.create_function(|lua, (_id, idx, role, data): (LuaValue, i64, String, Option<String>)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            let data = data.unwrap_or_default();
            check_message_budget(&g, None, data.len())?;
            let pos = resolve_clamped_chat_pos(g.messages.len(), idx);
            let norm_role = if role == "user" { "user" } else { "char" };
            g.messages.insert(
                pos,
                LuaChatMessage {
                    role: norm_role.into(),
                    data,
                    id: None,
                    time: None,
                },
            );
            Ok(())
        })?,
    )?;
    globals.set(
        "removeChat",
        lua.create_function(|lua, (_id, idx): (LuaValue, i64)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            if let Some(pos) = resolve_chat_index(g.messages.len(), idx) {
                g.messages.remove(pos);
            }
            Ok(())
        })?,
    )?;
    globals.set(
        "cutChat",
        lua.create_function(|lua, (_id, first, last): (LuaValue, i64, i64)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            let len = g.messages.len();
            let start = resolve_clamped_chat_pos(len, first);
            let end = resolve_clamped_chat_pos(len, last);
            g.messages = if start < end {
                g.messages[start..end].to_vec()
            } else {
                Vec::new()
            };
            Ok(())
        })?,
    )?;
    globals.set(
        "setFullChat",
        lua.create_function(|lua, (_id, list): (LuaValue, Table)| {
            let mut g = state_mut(lua)?;
            ensure_chat_writable(&g)?;
            let mut prior_by_id: HashMap<String, Option<i64>> = HashMap::new();
            for prev in &g.messages {
                if let Some(ref pid) = prev.id {
                    if !pid.is_empty() {
                        prior_by_id.insert(pid.clone(), prev.time);
                    }
                }
            }
            let mut seen_ids: HashSet<String> = HashSet::new();
            let mut next_msgs = Vec::new();
            let mut total_bytes = 0usize;
            for item in list.sequence_values::<Table>() {
                let tbl = item.map_err(|_| {
                    mlua::Error::RuntimeError("setFullChat 항목은 { role, data } 테이블이어야 합니다.".into())
                })?;
                let role: String = tbl.get("role").map_err(|_| {
                    mlua::Error::RuntimeError("setFullChat 항목에 문자열 role이 필요합니다.".into())
                })?;
                let data: String = tbl.get("data").map_err(|_| {
                    mlua::Error::RuntimeError("setFullChat 항목에 문자열 data가 필요합니다.".into())
                })?;
                if role != "user" && role != "char" {
                    return Err(mlua::Error::RuntimeError(
                        "setFullChat role은 'user' 또는 'char'여야 합니다.".into(),
                    ));
                }
                if next_msgs.len() >= MAX_LUA_MESSAGES {
                    return Err(mlua::Error::RuntimeError(
                        "Lua 채팅 메시지 개수 한도(10,000건)를 초과했습니다.".into(),
                    ));
                }
                total_bytes = total_bytes.saturating_add(data.len());
                if total_bytes > MAX_LUA_MESSAGE_BYTES {
                    return Err(mlua::Error::RuntimeError(
                        "Lua 채팅 메시지 총 용량 한도(64 MiB)를 초과했습니다.".into(),
                    ));
                }
                let id_val = tbl.get::<LuaValue>("id").unwrap_or(LuaValue::Nil);
                let chat_id_val = tbl.get::<LuaValue>("chatId").unwrap_or(LuaValue::Nil);
                let candidate_id = match id_val {
                    LuaValue::String(s) => s.to_str().ok().map(|v| v.to_string()),
                    _ => match chat_id_val {
                        LuaValue::String(s) => s.to_str().ok().map(|v| v.to_string()),
                        _ => None,
                    },
                };
                let (resolved_id, resolved_time) = match candidate_id {
                    Some(cid) if !cid.is_empty() && seen_ids.insert(cid.clone()) => {
                        let prior_time = prior_by_id.get(&cid).copied().flatten();
                        (Some(cid), prior_time)
                    }
                    _ => (None, None),
                };
                next_msgs.push(LuaChatMessage {
                    role,
                    data,
                    id: resolved_id,
                    time: resolved_time,
                });
            }
            g.messages = next_msgs;
            Ok(())
        })?,
    )?;

    globals.set(
        "__uifumi_hash",
        lua.create_function(|_lua, val: LuaValue| {
            let text = if matches!(val, LuaValue::Nil) {
                "null".to_string()
            } else {
                lua_val_to_string(&val)
            };
            let mut hasher = Sha256::new();
            hasher.update(text.as_bytes());
            Ok(format!("{:x}", hasher.finalize()))
        })?,
    )?;
    globals.set(
        "__uifumi_getTokens",
        lua.create_function(|lua, val: String| {
            let g = state_ref(lua)?;
            if is_display_event(&g.event) {
                return Ok(LuaValue::Nil);
            }
            Ok(LuaValue::Integer(estimate_tokens(&val) as i64))
        })?,
    )?;
    globals.set(
        "__uifumi_charImage",
        lua.create_function(|lua, ()| Ok(state_ref(lua)?.character_image.clone()))?,
    )?;
    globals.set(
        "__uifumi_interact",
        lua.create_function(
            |lua, (kind, val, default_val): (String, LuaValue, Option<LuaValue>)| {
                let mut g = state_mut(lua)?;
                ensure_interaction_allowed(&g)?;
                let default_str = if kind == "alertInput" {
                    match default_val {
                        None | Some(LuaValue::Nil) => None,
                        Some(LuaValue::String(s)) => {
                            let st = s.to_str()?.to_string();
                            if st.chars().count() > 10_000 {
                                return Err(mlua::Error::RuntimeError(
                                    "alertInput defaultValue 길이 한도(10,000자)를 초과했습니다."
                                        .into(),
                                ));
                            }
                            Some(st)
                        }
                        Some(v @ (LuaValue::Integer(_) | LuaValue::Number(_) | LuaValue::Boolean(_))) => {
                            Some(lua_val_to_string(&v))
                        }
                        Some(_) => {
                            return Err(mlua::Error::RuntimeError(
                                "alertInput defaultValue는 문자열·숫자·불리언이어야 합니다."
                                    .into(),
                            ));
                        }
                    }
                } else {
                    None
                };
                if let Some(ref def) = default_str {
                    push_bounded_log(
                        &mut g,
                        format!("[{kind}] {} (default={def})", lua_val_to_string(&val)),
                    )?;
                } else {
                    push_bounded_log(&mut g, format!("[{kind}] {}", lua_val_to_string(&val)))?;
                }
                match kind.as_str() {
                    "alertConfirm" => Ok(LuaValue::Boolean(true)),
                    "alertSelect" => Ok(LuaValue::String(lua.create_string("0")?)),
                    "alertInput" => Ok(LuaValue::String(
                        lua.create_string(default_str.as_deref().unwrap_or(""))?,
                    )),
                    _ => Ok(LuaValue::String(lua.create_string("")?)),
                }
            },
        )?,
    )?;
    globals.set(
        "__uifumi_model",
        lua.create_function(|lua, (method, prompt): (String, LuaValue)| {
            let mut g = state_mut(lua)?;
            ensure_interaction_allowed(&g)?;
            let summary = match &prompt {
                LuaValue::String(s) => s
                    .to_str()
                    .map(|x| x.chars().take(160).collect::<String>())
                    .unwrap_or_default(),
                LuaValue::Table(tbl) => {
                    let count = tbl.raw_len();
                    format!("<messages:{count}>")
                }
                other => lua_val_to_string(other).chars().take(160).collect(),
            };
            push_bounded_log(&mut g, format!("[{method}] {summary}"))?;
            Ok(g.llm_mock.clone().unwrap_or_default())
        })?,
    )?;

    globals.set(
        "alertNormal",
        lua.create_function(|lua, (_id, msg): (LuaValue, String)| {
            let mut g = state_mut(lua)?;
            ensure_interaction_allowed(&g)?;
            push_bounded_log(&mut g, format!("[alert] {msg}"))
        })?,
    )?;
    globals.set(
        "alertError",
        lua.create_function(|lua, (_id, msg): (LuaValue, String)| {
            let mut g = state_mut(lua)?;
            ensure_interaction_allowed(&g)?;
            push_bounded_log(&mut g, format!("[error] {msg}"))
        })?,
    )?;
    let log_fn = lua.create_function(|lua, args: MultiValue| {
        let joined = args
            .iter()
            .map(lua_val_to_string)
            .collect::<Vec<_>>()
            .join(" ");
        let mut g = state_mut(lua)?;
        push_bounded_log(&mut g, joined)
    })?;
    globals.set("log", log_fn.clone())?;
    globals.set("logMain", log_fn.clone())?;
    globals.set("print", log_fn)?;
    globals.set(
        "reloadDisplay",
        lua.create_function(|lua, _id: LuaValue| {
            let mut g = state_mut(lua)?;
            push_bounded_log(&mut g, "[effect] reloadDisplay".into())
        })?,
    )?;
    globals.set(
        "reloadChat",
        lua.create_function(|lua, _id: LuaValue| {
            let mut g = state_mut(lua)?;
            push_bounded_log(&mut g, "[effect] reloadChat".into())
        })?,
    )?;
    globals.set(
        "stopChat",
        lua.create_function(|lua, _id: LuaValue| {
            let mut g = state_mut(lua)?;
            push_bounded_log(&mut g, "[effect] stopChat".into())
        })?,
    )?;

    Ok(())
}
