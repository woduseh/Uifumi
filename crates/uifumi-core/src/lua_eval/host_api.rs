use super::{is_display_event, lua_val_to_string, LuaHostState};
use mlua::{serde::SerializeOptions, AppDataRef, AppDataRefMut, Lua, LuaSerdeExt, MultiValue, Value as LuaValue};
use serde_json::Value as JsonValue;

fn state_ref(lua: &Lua) -> mlua::Result<AppDataRef<'_, LuaHostState>> {
    lua.app_data_ref::<LuaHostState>()
        .ok_or_else(|| mlua::Error::RuntimeError("LuaHostState가 초기화되지 않았습니다.".into()))
}

fn state_mut(lua: &Lua) -> mlua::Result<AppDataRefMut<'_, LuaHostState>> {
    lua.app_data_mut::<LuaHostState>()
        .ok_or_else(|| mlua::Error::RuntimeError("LuaHostState가 초기화되지 않았습니다.".into()))
}

fn resolve_chat_index(len: usize, idx: i64) -> Option<usize> {
    let len_i64 = len as i64;
    let resolved = if idx < 0 { len_i64 + idx } else { idx };
    (resolved >= 0 && resolved < len_i64).then_some(resolved as usize)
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
                .cloned()
                .unwrap_or_else(|| "null".to_string()))
        })?,
    )?;
    globals.set(
        "setChatVar",
        lua.create_function(|lua, (_id, key, val): (LuaValue, String, LuaValue)| {
            state_mut(lua)?.vars.insert(key, lua_val_to_string(&val));
            Ok(())
        })?,
    )?;
    globals.set(
        "setChatVarChanged",
        lua.create_function(|lua, (_id, key, val): (LuaValue, String, LuaValue)| {
            let mut g = state_mut(lua)?;
            let next = lua_val_to_string(&val);
            if g.vars.get(&key).map(|s| s.as_str()) == Some(next.as_str()) {
                return Ok(LuaValue::Nil);
            }
            g.vars.insert(key, next);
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
            let st = &mut *guard;
            Ok(crate::simulate::eval_cbs_text(
                &text,
                &st.char_name,
                &st.user_name,
                &mut st.vars,
                &st.toggles,
            ))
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
        "getDescription",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.description.clone()))?,
    )?;
    globals.set(
        "getCharacterFirstMessage",
        lua.create_function(|lua, _id: LuaValue| Ok(state_ref(lua)?.first_message.clone()))?,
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
            let (role, data) = &g.messages[pos];
            let tbl = lua.create_table()?;
            tbl.set("role", role.as_str())?;
            tbl.set("data", data.as_str())?;
            Ok(LuaValue::Table(tbl))
        })?,
    )?;
    globals.set(
        "getChatData",
        lua.create_function(|lua, (_id, idx): (LuaValue, i64)| {
            let g = state_ref(lua)?;
            Ok(resolve_chat_index(g.messages.len(), idx)
                .map(|pos| g.messages[pos].1.clone())
                .unwrap_or_default())
        })?,
    )?;
    globals.set(
        "getChatRole",
        lua.create_function(|lua, (_id, idx): (LuaValue, i64)| {
            let g = state_ref(lua)?;
            Ok(resolve_chat_index(g.messages.len(), idx)
                .map(|pos| g.messages[pos].0.clone())
                .unwrap_or_default())
        })?,
    )?;
    globals.set(
        "getFullChat",
        lua.create_function(|lua, _id: LuaValue| {
            let g = state_ref(lua)?;
            let arr = lua.create_table()?;
            for (i, (role, data)) in g.messages.iter().enumerate() {
                let item = lua.create_table()?;
                item.set("role", role.as_str())?;
                item.set("data", data.as_str())?;
                arr.set(i + 1, item)?;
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
                .find(|(r, _)| r == "user")
                .map(|(_, d)| d.clone())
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
                .find(|(r, _)| r == "char")
                .map(|(_, d)| d.clone())
                .unwrap_or_else(|| g.first_message.clone()))
        })?,
    )?;
    globals.set(
        "addChat",
        lua.create_function(|lua, (_id, role, data): (LuaValue, String, String)| {
            let mut g = state_mut(lua)?;
            if is_display_event(&g.event) {
                return Err(mlua::Error::RuntimeError(
                    "display 이벤트에서는 채팅을 수정할 수 없습니다.".into(),
                ));
            }
            let norm_role = if role == "user" { "user" } else { "char" };
            g.messages.push((norm_role.into(), data));
            Ok(())
        })?,
    )?;
    globals.set(
        "setChat",
        lua.create_function(|lua, (_id, idx, data): (LuaValue, i64, String)| {
            let mut g = state_mut(lua)?;
            if is_display_event(&g.event) {
                return Err(mlua::Error::RuntimeError(
                    "display 이벤트에서는 채팅을 수정할 수 없습니다.".into(),
                ));
            }
            if let Some(pos) = resolve_chat_index(g.messages.len(), idx) {
                g.messages[pos].1 = data;
            }
            Ok(())
        })?,
    )?;

    globals.set(
        "alertNormal",
        lua.create_function(|lua, (_id, msg): (LuaValue, String)| {
            state_mut(lua)?.logs.push(format!("[alert] {msg}"));
            Ok(())
        })?,
    )?;
    globals.set(
        "alertError",
        lua.create_function(|lua, (_id, msg): (LuaValue, String)| {
            state_mut(lua)?.logs.push(format!("[error] {msg}"));
            Ok(())
        })?,
    )?;
    let log_fn = lua.create_function(|lua, args: MultiValue| {
        let joined = args
            .iter()
            .map(lua_val_to_string)
            .collect::<Vec<_>>()
            .join(" ");
        state_mut(lua)?.logs.push(joined);
        Ok(())
    })?;
    globals.set("log", log_fn.clone())?;
    globals.set("print", log_fn)?;
    globals.set(
        "reloadDisplay",
        lua.create_function(|lua, _id: LuaValue| {
            state_mut(lua)?.logs.push("[effect] reloadDisplay".into());
            Ok(())
        })?,
    )?;
    globals.set(
        "stopChat",
        lua.create_function(|lua, _id: LuaValue| {
            state_mut(lua)?.logs.push("[effect] stopChat".into());
            Ok(())
        })?,
    )?;

    Ok(())
}
