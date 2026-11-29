use crate::{
    sections::{combine_lua_sections, CodeSection},
    workspace::{LuaTriggerItem, WorkspaceDocument},
};
use mlua::{
    Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, MultiValue, StdLib, Table,
    Value as LuaValue, VmState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

const LUA_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
const LUA_INSTRUCTION_STEP: u32 = 2_000;
const LUA_MAX_INSTRUCTIONS: usize = 250_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TriggerTrace {
    pub name: String,
    pub event: String,
    pub executed: bool,
    pub reason: String,
}

struct LuaHostState {
    char_name: String,
    user_name: String,
    description: String,
    first_message: String,
    background_html: String,
    global_note: String,
    event: String,
    vars: BTreeMap<String, String>,
    toggles: BTreeMap<String, String>,
    messages: Vec<(String, String)>,
    logs: Vec<String>,
}

pub struct LuaRunOutput {
    pub text: String,
    pub vars: BTreeMap<String, String>,
    pub logs: Vec<String>,
    pub traces: Vec<TriggerTrace>,
    pub error: Option<String>,
}

struct GroupedLuaTrigger {
    label: String,
    event: String,
    conditions: Vec<JsonValue>,
    code: String,
}

fn lua_val_to_string(v: &LuaValue) -> String {
    match v {
        LuaValue::Nil => "nil".into(),
        LuaValue::Boolean(b) => b.to_string(),
        LuaValue::Integer(n) => n.to_string(),
        LuaValue::Number(f) => {
            if f.fract().abs() < 1e-9 && f.is_finite() {
                format!("{}", f.round() as i64)
            } else {
                f.to_string()
            }
        }
        LuaValue::String(s) => s.to_str().map(|x| x.to_string()).unwrap_or_default(),
        other => format!("{other:?}"),
    }
}

pub(crate) fn event_matches(trigger_event: &str, sim_event: &str) -> bool {
    let t = trigger_event.trim().to_ascii_lowercase();
    let s = sim_event.trim().to_ascii_lowercase();
    match t.as_str() {
        "" | "start" => s == "start",
        "input" | "editinput" => matches!(s.as_str(), "input" | "editinput"),
        "output" | "editoutput" => matches!(s.as_str(), "output" | "editoutput"),
        "display" | "editdisplay" => matches!(s.as_str(), "display" | "editdisplay"),
        "request" | "editprocess" | "editrequest" => {
            matches!(s.as_str(), "request" | "editprocess" | "editrequest")
        }
        "manual" | "button" => matches!(s.as_str(), "manual" | "button"),
        other => other == s,
    }
}

fn registers_lua_callbacks(code: &str) -> bool {
    code.contains("listenEdit")
        || code.contains("function onStart")
        || code.contains("function onInput")
        || code.contains("function onOutput")
        || code.contains("function onButtonClick")
}

fn compare_values(lhs: &str, rhs: &str, op: &str) -> bool {
    let l = lhs.trim();
    let r = rhs.trim();
    let cmp_num = |f: fn(f64, f64) -> bool, s: fn(&str, &str) -> bool| match (
        l.parse::<f64>(),
        r.parse::<f64>(),
    ) {
        (Ok(a), Ok(b)) => f(a, b),
        _ => s(l, r),
    };
    match op.trim().to_ascii_lowercase().as_str() {
        "=" | "==" | "equal" => l == r,
        "!=" | "notequal" => l != r,
        ">" | "greater" => cmp_num(|a, b| a > b, |a, b| a > b),
        "<" | "less" => cmp_num(|a, b| a < b, |a, b| a < b),
        ">=" | "greaterequal" => cmp_num(|a, b| a >= b, |a, b| a >= b),
        "<=" | "lessequal" => cmp_num(|a, b| a <= b, |a, b| a <= b),
        "true" => matches!(l.to_ascii_lowercase().as_str(), "1" | "true"),
        "null" => l.is_empty() || l.eq_ignore_ascii_case("null"),
        _ => l == r,
    }
}

pub(crate) fn eval_trigger_conditions(
    conditions: &[JsonValue],
    vars: &BTreeMap<String, String>,
    chat_len: usize,
    user_msg: &str,
) -> Result<(), String> {
    for cond in conditions {
        let Some(obj) = cond.as_object() else {
            continue;
        };
        let ctype = obj
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let op = obj
            .get("operator")
            .and_then(|v| v.as_str())
            .unwrap_or("=");
        let rhs = obj
            .get("value")
            .map(|v| match v {
                JsonValue::String(s) => s.clone(),
                JsonValue::Null => String::new(),
                other => other.to_string(),
            })
            .unwrap_or_default();

        match ctype.as_str() {
            "var" | "value" => {
                let var_name = obj.get("var").and_then(|v| v.as_str()).unwrap_or("");
                let actual = vars.get(var_name).map(|s| s.as_str()).unwrap_or("");
                if !compare_values(actual, &rhs, op) {
                    return Err(format!("condition-false:{var_name}({actual}) {op} {rhs}"));
                }
            }
            "chatindex" => {
                let actual = chat_len.to_string();
                if !compare_values(&actual, &rhs, op) {
                    return Err(format!("condition-false:chatindex({actual}) {op} {rhs}"));
                }
            }
            "exists" | "exists2" => {
                let hay = user_msg.to_lowercase();
                let needle = rhs.to_lowercase();
                if !needle.is_empty() && !hay.contains(&needle) {
                    return Err(format!("condition-false:exists({rhs})"));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn apply_non_lua_triggers(
    triggers: &[JsonValue],
    event: &str,
    chat_len: usize,
    user_msg: &str,
    vars: &mut BTreeMap<String, String>,
    traces: &mut Vec<TriggerTrace>,
) {
    for trig in triggers {
        let Some(obj) = trig.as_object() else {
            continue;
        };
        if obj.contains_key("__uifumi_lua_trigger__") {
            continue;
        }
        let name = obj
            .get("comment")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("trigger")
            .to_string();
        let trig_event = obj
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("start")
            .to_string();

        if !event_matches(&trig_event, event) {
            traces.push(TriggerTrace {
                name,
                event: trig_event.clone(),
                executed: false,
                reason: format!("skipped:event={trig_event}"),
            });
            continue;
        }

        let conditions = obj
            .get("conditions")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if let Err(reason) = eval_trigger_conditions(conditions, vars, chat_len, user_msg) {
            traces.push(TriggerTrace {
                name,
                event: trig_event,
                executed: false,
                reason,
            });
            continue;
        }

        let mut applied = false;
        if let Some(effects) = obj.get("effect").and_then(|v| v.as_array()) {
            for eff in effects {
                let Some(eo) = eff.as_object() else {
                    continue;
                };
                let etype = eo
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(etype.as_str(), "v2setvar" | "setvar") {
                    let var_name = eo.get("var").and_then(|v| v.as_str()).unwrap_or("");
                    if var_name.is_empty() {
                        continue;
                    }
                    let val_str = eo
                        .get("value")
                        .map(|v| match v {
                            JsonValue::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .unwrap_or_default();
                    let op = eo.get("operator").and_then(|v| v.as_str()).unwrap_or("=");
                    match op {
                        "+=" => {
                            let cur = vars
                                .get(var_name)
                                .and_then(|s| s.parse::<f64>().ok())
                                .unwrap_or(0.0);
                            let delta = val_str.parse::<f64>().unwrap_or(0.0);
                            let next = cur + delta;
                            let formatted = if (next.fract()).abs() < 1e-9 {
                                format!("{}", next.round() as i64)
                            } else {
                                next.to_string()
                            };
                            vars.insert(var_name.to_string(), formatted);
                        }
                        "-=" => {
                            let cur = vars
                                .get(var_name)
                                .and_then(|s| s.parse::<f64>().ok())
                                .unwrap_or(0.0);
                            let delta = val_str.parse::<f64>().unwrap_or(0.0);
                            let next = cur - delta;
                            let formatted = if (next.fract()).abs() < 1e-9 {
                                format!("{}", next.round() as i64)
                            } else {
                                next.to_string()
                            };
                            vars.insert(var_name.to_string(), formatted);
                        }
                        _ => {
                            vars.insert(var_name.to_string(), val_str);
                        }
                    }
                    applied = true;
                }
            }
        }
        traces.push(TriggerTrace {
            name,
            event: trig_event,
            executed: applied,
            reason: if applied {
                "structured-effect".into()
            } else {
                "no-supported-effect".into()
            },
        });
    }
}

fn collect_trigger_groups(items: &[LuaTriggerItem]) -> Vec<GroupedLuaTrigger> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<&LuaTriggerItem>> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        let tid = if !item.trigger_id.is_empty() {
            item.trigger_id.clone()
        } else if !item.id.is_empty() {
            item.id.clone()
        } else {
            format!("lua_{idx}")
        };
        if !groups.contains_key(&tid) {
            order.push(tid.clone());
        }
        groups.entry(tid).or_default().push(item);
    }

    let mut out = Vec::new();
    for tid in order {
        if let Some(group) = groups.get(&tid) {
            let first = group[0];
            let label = if first.name.is_empty() {
                tid.clone()
            } else {
                first.name.clone()
            };
            let code = if group.len() == 1 {
                first.content.clone()
            } else {
                let secs: Vec<CodeSection> = group
                    .iter()
                    .map(|g| CodeSection {
                        name: g.name.clone(),
                        content: g.content.clone(),
                        explicit_header: false,
                        ..Default::default()
                    })
                    .collect();
                combine_lua_sections(&secs)
            };
            if !code.trim().is_empty() {
                out.push(GroupedLuaTrigger {
                    label,
                    event: if first.event.is_empty() {
                        "start".into()
                    } else {
                        first.event.clone()
                    },
                    conditions: first.conditions.clone(),
                    code,
                });
            }
        }
    }
    out
}

pub fn run_sandboxed_lua(
    doc: &WorkspaceDocument,
    event: &str,
    user_message: &str,
    input_text: &str,
    user_name: &str,
    mut vars: BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> LuaRunOutput {
    let mut messages = Vec::new();
    if !doc.first_message.is_empty() {
        messages.push(("char".to_string(), doc.first_message.clone()));
    }
    if !user_message.is_empty() {
        messages.push(("user".to_string(), user_message.to_string()));
    }

    let mut traces = Vec::new();
    apply_non_lua_triggers(
        &doc.trigger_scripts,
        event,
        messages.len(),
        user_message,
        &mut vars,
        &mut traces,
    );

    let all_groups = collect_trigger_groups(&doc.lua_triggers);
    let mut runnable_chunks: Vec<(String, String)> = Vec::new();

    for grp in all_groups {
        if let Err(reason) =
            eval_trigger_conditions(&grp.conditions, &vars, messages.len(), user_message)
        {
            traces.push(TriggerTrace {
                name: grp.label,
                event: grp.event,
                executed: false,
                reason,
            });
            continue;
        }
        if event_matches(&grp.event, event) {
            traces.push(TriggerTrace {
                name: grp.label.clone(),
                event: grp.event.clone(),
                executed: true,
                reason: format!("event:{event}"),
            });
            runnable_chunks.push((grp.label, grp.code));
        } else if registers_lua_callbacks(&grp.code) {
            traces.push(TriggerTrace {
                name: grp.label.clone(),
                event: grp.event.clone(),
                executed: true,
                reason: "callback-register".into(),
            });
            runnable_chunks.push((grp.label, grp.code));
        } else {
            traces.push(TriggerTrace {
                name: grp.label,
                event: grp.event.clone(),
                executed: false,
                reason: format!("skipped:event={}", grp.event),
            });
        }
    }

    if runnable_chunks.is_empty() {
        return LuaRunOutput {
            text: input_text.to_string(),
            vars,
            logs: Vec::new(),
            traces,
            error: None,
        };
    }

    let state = Arc::new(Mutex::new(LuaHostState {
        char_name: doc.manifest.name.clone(),
        user_name: user_name.to_string(),
        description: doc.description.clone(),
        first_message: doc.first_message.clone(),
        background_html: doc.background_html.clone(),
        global_note: doc.global_note.clone(),
        event: event.to_string(),
        vars,
        toggles: toggles.clone(),
        messages,
        logs: Vec::new(),
    }));

    let run_res = execute_vm(
        &runnable_chunks,
        event,
        user_message,
        input_text,
        Arc::clone(&state),
    );
    let guard = state.lock().unwrap();
    match run_res {
        Ok(next_text) => LuaRunOutput {
            text: next_text,
            vars: guard.vars.clone(),
            logs: guard.logs.clone(),
            traces,
            error: None,
        },
        Err(err) => LuaRunOutput {
            text: input_text.to_string(),
            vars: guard.vars.clone(),
            logs: guard.logs.clone(),
            traces,
            error: Some(err),
        },
    }
}

fn execute_vm(
    chunks: &[(String, String)],
    event: &str,
    user_message: &str,
    input_text: &str,
    state: Arc<Mutex<LuaHostState>>,
) -> Result<String, String> {
    let stdlib = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
    let lua = Lua::new_with(stdlib, LuaOptions::default()).map_err(|e| e.to_string())?;
    let _ = lua.set_memory_limit(LUA_MEMORY_LIMIT_BYTES);

    let step_counter = Arc::new(AtomicUsize::new(0));
    let step_clone = Arc::clone(&step_counter);
    let _ = lua.set_hook(
        HookTriggers::new().every_nth_instruction(LUA_INSTRUCTION_STEP),
        move |_lua, _debug| {
            let count = step_clone.fetch_add(LUA_INSTRUCTION_STEP as usize, Ordering::Relaxed)
                + LUA_INSTRUCTION_STEP as usize;
            if count > LUA_MAX_INSTRUCTIONS {
                return Err(mlua::Error::RuntimeError(
                    "Lua 실행 제한(250,000 명령어)을 초과했습니다 (무한 루프 의심)".into(),
                ));
            }
            Ok(VmState::Continue)
        },
    );

    register_risu_host_api(&lua, Arc::clone(&state)).map_err(|e| e.to_string())?;

    let prelude = r#"
__callbacks = { editRequest = {}, editDisplay = {}, editInput = {}, editOutput = {} }
function require(name)
  if name == 'json' then return json end
  error('지원하지 않는 Lua 모듈입니다: ' .. tostring(name))
end
function async(fn)
  if type(fn) ~= 'function' then error('async에는 함수를 전달해야 합니다') end
  return function(...) return fn(...) end
end
function getState(id, name)
  local raw = getChatVar(id, '__' .. tostring(name))
  if raw == nil or raw == '' or raw == 'null' then return nil end
  local ok, decoded = pcall(json.decode, raw)
  if ok then return decoded else return nil end
end
function setState(id, name, value)
  setChatVar(id, '__' .. tostring(name), json.encode(value))
end
function setStateChanged(id, name, value)
  return setChatVarChanged(id, '__' .. tostring(name), json.encode(value))
end
function listenEdit(ev, fn)
  if type(fn) ~= 'function' or not __callbacks[ev] then
    error('유효하지 않은 listenEdit 호출입니다: ' .. tostring(ev))
  end
  table.insert(__callbacks[ev], fn)
end
"#;
    lua.load(prelude)
        .set_name("uifumi:prelude")
        .exec()
        .map_err(|e| e.to_string())?;

    for (label, code) in chunks {
        lua.load(code.as_str())
            .set_name(format!("uifumi:{label}"))
            .exec()
            .map_err(|e| format!("[{label}] {e}"))?;
    }

    let globals = lua.globals();
    let trigger_id = "uifumi-sim";
    let norm_ev = event.to_ascii_lowercase();
    let mut current_text = input_text.to_string();

    let hook_fn_name = match norm_ev.as_str() {
        "start" => Some("onStart"),
        "input" | "editinput" => Some("onInput"),
        "output" | "editoutput" => Some("onOutput"),
        "button" => Some("onButtonClick"),
        _ => None,
    };

    if let Some(fn_name) = hook_fn_name {
        if let Ok(func) = globals.get::<Function>(fn_name) {
            let arg = if norm_ev.contains("input") {
                user_message
            } else {
                current_text.as_str()
            };
            func.call::<LuaValue>((trigger_id, arg))
                .map_err(|e| format!("[{fn_name}] {e}"))?;
        }
    }

    let edit_key = match norm_ev.as_str() {
        "display" | "editdisplay" => Some("editDisplay"),
        "input" | "editinput" => Some("editInput"),
        "output" | "editoutput" => Some("editOutput"),
        "request" | "editprocess" | "editrequest" => Some("editRequest"),
        _ => None,
    };

    if let Some(cb_key) = edit_key {
        let callbacks: Table = globals
            .get::<Table>("__callbacks")
            .and_then(|t| t.get::<Table>(cb_key))
            .map_err(|e| e.to_string())?;
        for pair in callbacks.sequence_values::<Function>() {
            let cb = pair.map_err(|e| e.to_string())?;
            let next_val: LuaValue = cb
                .call((trigger_id, current_text.as_str()))
                .map_err(|e| format!("[listenEdit:{cb_key}] {e}"))?;
            if let LuaValue::String(s) = next_val {
                if let Ok(st) = s.to_str() {
                    current_text = st.to_string();
                }
            }
        }
    }

    Ok(current_text)
}

fn register_risu_host_api(lua: &Lua, state: Arc<Mutex<LuaHostState>>) -> mlua::Result<()> {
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
            lua.to_value(&jv)
        })?,
    )?;
    globals.set("json", json_tbl)?;

    {
        let st = Arc::clone(&state);
        globals.set(
            "getChatVar",
            lua.create_function(move |_, (_id, key): (LuaValue, String)| {
                let g = st.lock().unwrap();
                Ok(g.vars
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| "null".to_string()))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "setChatVar",
            lua.create_function(move |_, (_id, key, val): (LuaValue, String, LuaValue)| {
                let mut g = st.lock().unwrap();
                g.vars.insert(key, lua_val_to_string(&val));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "setChatVarChanged",
            lua.create_function(move |_, (_id, key, val): (LuaValue, String, LuaValue)| {
                let mut g = st.lock().unwrap();
                let next = lua_val_to_string(&val);
                if g.vars.get(&key).map(|s| s.as_str()) == Some(next.as_str()) {
                    return Ok(LuaValue::Nil);
                }
                g.vars.insert(key, next);
                Ok(LuaValue::Boolean(true))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getGlobalVar",
            lua.create_function(move |_, (_id, key): (LuaValue, String)| {
                let g = st.lock().unwrap();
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
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "cbs",
            lua.create_function(move |_, text: String| {
                let mut g = st.lock().unwrap();
                let char_name = g.char_name.clone();
                let user_name = g.user_name.clone();
                let toggles = g.toggles.clone();
                let out = crate::simulate::eval_cbs_text(
                    &text,
                    &char_name,
                    &user_name,
                    &mut g.vars,
                    &toggles,
                );
                Ok(out)
            })?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        globals.set(
            "getName",
            lua.create_function(move |_, _id: LuaValue| Ok(st.lock().unwrap().char_name.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getPersonaName",
            lua.create_function(move |_, _id: LuaValue| Ok(st.lock().unwrap().user_name.clone()))?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getDescription",
            lua.create_function(move |_, _id: LuaValue| {
                Ok(st.lock().unwrap().description.clone())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getCharacterFirstMessage",
            lua.create_function(move |_, _id: LuaValue| {
                Ok(st.lock().unwrap().first_message.clone())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getBackgroundEmbedding",
            lua.create_function(move |_, _id: LuaValue| {
                Ok(st.lock().unwrap().background_html.clone())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getAuthorsNote",
            lua.create_function(move |_, _id: LuaValue| {
                Ok(st.lock().unwrap().global_note.clone())
            })?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        globals.set(
            "getChatLength",
            lua.create_function(move |_, _id: LuaValue| {
                Ok(st.lock().unwrap().messages.len() as i64)
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getChat",
            lua.create_function(move |lua, (_id, idx): (LuaValue, i64)| {
                let g = st.lock().unwrap();
                let len = g.messages.len() as i64;
                let resolved = if idx < 0 { len + idx } else { idx };
                if resolved < 0 || resolved >= len {
                    return Ok(LuaValue::Nil);
                }
                let (role, data) = &g.messages[resolved as usize];
                let tbl = lua.create_table()?;
                tbl.set("role", role.as_str())?;
                tbl.set("data", data.as_str())?;
                Ok(LuaValue::Table(tbl))
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getChatData",
            lua.create_function(move |_, (_id, idx): (LuaValue, i64)| {
                let g = st.lock().unwrap();
                let len = g.messages.len() as i64;
                let resolved = if idx < 0 { len + idx } else { idx };
                if resolved < 0 || resolved >= len {
                    return Ok(String::new());
                }
                Ok(g.messages[resolved as usize].1.clone())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getChatRole",
            lua.create_function(move |_, (_id, idx): (LuaValue, i64)| {
                let g = st.lock().unwrap();
                let len = g.messages.len() as i64;
                let resolved = if idx < 0 { len + idx } else { idx };
                if resolved < 0 || resolved >= len {
                    return Ok(String::new());
                }
                Ok(g.messages[resolved as usize].0.clone())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getFullChat",
            lua.create_function(move |lua, _id: LuaValue| {
                let g = st.lock().unwrap();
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
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getUserLastMessage",
            lua.create_function(move |_, _id: LuaValue| {
                let g = st.lock().unwrap();
                let found = g
                    .messages
                    .iter()
                    .rev()
                    .find(|(r, _)| r == "user")
                    .map(|(_, d)| d.clone())
                    .unwrap_or_default();
                Ok(found)
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "getCharacterLastMessage",
            lua.create_function(move |_, _id: LuaValue| {
                let g = st.lock().unwrap();
                let found = g
                    .messages
                    .iter()
                    .rev()
                    .find(|(r, _)| r == "char")
                    .map(|(_, d)| d.clone())
                    .unwrap_or_else(|| g.first_message.clone());
                Ok(found)
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "addChat",
            lua.create_function(move |_, (_id, role, data): (LuaValue, String, String)| {
                let mut g = st.lock().unwrap();
                if matches!(g.event.to_ascii_lowercase().as_str(), "display" | "editdisplay") {
                    return Err(mlua::Error::RuntimeError(
                        "display 이벤트에서는 채팅을 수정할 수 없습니다.".into(),
                    ));
                }
                let norm_role = if role == "user" { "user" } else { "char" };
                g.messages.push((norm_role.into(), data));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "setChat",
            lua.create_function(move |_, (_id, idx, data): (LuaValue, i64, String)| {
                let mut g = st.lock().unwrap();
                if matches!(g.event.to_ascii_lowercase().as_str(), "display" | "editdisplay") {
                    return Err(mlua::Error::RuntimeError(
                        "display 이벤트에서는 채팅을 수정할 수 없습니다.".into(),
                    ));
                }
                let len = g.messages.len() as i64;
                let resolved = if idx < 0 { len + idx } else { idx };
                if resolved >= 0 && resolved < len {
                    g.messages[resolved as usize].1 = data;
                }
                Ok(())
            })?,
        )?;
    }

    {
        let st = Arc::clone(&state);
        globals.set(
            "alertNormal",
            lua.create_function(move |_, (_id, msg): (LuaValue, String)| {
                st.lock().unwrap().logs.push(format!("[alert] {msg}"));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "alertError",
            lua.create_function(move |_, (_id, msg): (LuaValue, String)| {
                st.lock().unwrap().logs.push(format!("[error] {msg}"));
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        let log_fn = lua.create_function(move |_, args: MultiValue| {
            let joined = args
                .iter()
                .map(lua_val_to_string)
                .collect::<Vec<_>>()
                .join(" ");
            st.lock().unwrap().logs.push(joined);
            Ok(())
        })?;
        globals.set("log", log_fn.clone())?;
        globals.set("print", log_fn)?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "reloadDisplay",
            lua.create_function(move |_, _id: LuaValue| {
                st.lock().unwrap().logs.push("[effect] reloadDisplay".into());
                Ok(())
            })?,
        )?;
    }
    {
        let st = Arc::clone(&state);
        globals.set(
            "stopChat",
            lua.create_function(move |_, _id: LuaValue| {
                st.lock().unwrap().logs.push("[effect] stopChat".into());
                Ok(())
            })?,
        )?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{ArtifactKind, WorkspaceManifest};
    use serde_json::json;

    #[test]
    fn executes_risu_lua_triggers_state_and_listen_edit() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "우이".into(),
                ..Default::default()
            },
            lua_triggers: vec![LuaTriggerItem {
                id: "t1".into(),
                trigger_id: "t1".into(),
                name: "init".into(),
                event: "output".into(),
                content: r#"
function onOutput(id, text)
  local hp = tonumber(getChatVar(id, 'hp')) or 100
  setChatVar(id, 'hp', hp - 15)
  setState(id, 'party', { leader = getName(id), members = 2 })
  alertNormal(id, 'HP updated: ' .. getChatVar(id, 'hp'))
end
listenEdit('editOutput', function(id, text)
  return text .. ' [HP=' .. getChatVar(id, 'hp') .. ']'
end)
"#
                .into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let mut vars = BTreeMap::new();
        vars.insert("hp".into(), "100".into());
        let out = run_sandboxed_lua(
            &doc,
            "editoutput",
            "공격!",
            "공격이 적중했다.",
            "재연",
            vars,
            &BTreeMap::new(),
        );
        assert!(out.error.is_none(), "lua error: {:?}", out.error);
        assert_eq!(out.vars.get("hp").map(String::as_str), Some("85"));
        assert!(out
            .vars
            .get("__party")
            .map(|s| s.contains("우이"))
            .unwrap_or(false));
        assert_eq!(out.text, "공격이 적중했다. [HP=85]");
        assert!(out.logs.iter().any(|l| l.contains("HP updated: 85")));
    }

    #[test]
    fn filters_triggers_by_event_and_conditions_while_keeping_callback_compat() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            lua_triggers: vec![
                LuaTriggerItem {
                    id: "t_start".into(),
                    trigger_id: "t_start".into(),
                    name: "start_init".into(),
                    event: "start".into(),
                    conditions: vec![json!({ "type": "var", "var": "ready", "value": "1", "operator": "=" })],
                    content: "setChatVar('id', 'hp', '999')".into(),
                    ..Default::default()
                },
                LuaTriggerItem {
                    id: "t_legacy".into(),
                    trigger_id: "t_legacy".into(),
                    name: "legacy_display".into(),
                    event: "start".into(),
                    content: "listenEdit('editDisplay', function(id, t) return t .. ' [OK]' end)"
                        .into(),
                    ..Default::default()
                },
            ],
            trigger_scripts: vec![json!({
                "comment": "turn_inc",
                "type": "display",
                "conditions": [{ "type": "var", "var": "ready", "value": "1", "operator": "=" }],
                "effect": [{ "type": "v2SetVar", "var": "turn", "operator": "+=", "value": "1" }]
            })],
            ..Default::default()
        };

        let mut vars = BTreeMap::new();
        vars.insert("ready".into(), "1".into());
        vars.insert("hp".into(), "50".into());
        vars.insert("turn".into(), "2".into());

        let out = run_sandboxed_lua(&doc, "editdisplay", "", "hello", "User", vars, &BTreeMap::new());
        assert!(out.error.is_none());
        // Imperative start-only trigger was skipped during display
        assert_eq!(out.vars.get("hp").map(String::as_str), Some("50"));
        // Non-Lua display trigger incremented turn
        assert_eq!(out.vars.get("turn").map(String::as_str), Some("3"));
        // Legacy callback-register trigger still ran listenEdit('editDisplay')
        assert_eq!(out.text, "hello [OK]");
        assert!(out
            .traces
            .iter()
            .any(|t| t.name == "start_init" && !t.executed));
        assert!(out
            .traces
            .iter()
            .any(|t| t.name == "legacy_display" && t.executed));
    }

    #[test]
    fn aborts_infinite_loop_within_instruction_budget() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            lua_triggers: vec![LuaTriggerItem {
                id: "inf".into(),
                trigger_id: "inf".into(),
                name: "loop".into(),
                event: "start".into(),
                content: "while true do end".into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let out = run_sandboxed_lua(
            &doc,
            "start",
            "",
            "hello",
            "User",
            BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(
            out.error
                .as_deref()
                .map(|e| e.contains("실행 제한"))
                .unwrap_or(false),
            "expected instruction limit error, got {:?}",
            out.error
        );
    }
}
