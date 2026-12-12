mod host_api;

use crate::{
    lua_analysis::registers_lua_callbacks,
    simulate::{cbs_eval::format_number, SimChatMessage, SimulationState},
    workspace::{rebuild_triggers, LuaTriggerItem, WorkspaceDocument},
};
use mlua::{
    chunk::ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value as LuaValue,
    VmState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const LUA_MEMORY_LIMIT_BYTES: usize = 16 * 1024 * 1024;
const LUA_INSTRUCTION_STEP: u32 = 10_000;
const LUA_MAX_INSTRUCTIONS: usize = 2_000_000;
const LUA_WALL_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct TriggerTrace {
    pub name: String,
    pub event: String,
    pub executed: bool,
    pub reason: String,
}

#[derive(Default)]
pub(super) struct LuaHostState {
    pub simulation: SimulationState,
    pub char_name: String,
    pub user_name: String,
    pub description: String,
    pub personality: String,
    pub scenario: String,
    pub first_message: String,
    pub background_html: String,
    pub global_note: String,
    pub event: String,
    pub vars: BTreeMap<String, String>,
    pub toggles: BTreeMap<String, String>,
    pub messages: Vec<(String, String)>,
    pub logs: Vec<String>,
    pub aborted: Arc<AtomicBool>,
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

pub(super) fn lua_val_to_string(v: &LuaValue) -> String {
    match v {
        LuaValue::Nil => "nil".into(),
        LuaValue::Boolean(b) => b.to_string(),
        LuaValue::Integer(n) => n.to_string(),
        LuaValue::Number(f) => {
            if f.fract().abs() < 1e-9
                && f.is_finite()
                && (-9_007_199_254_740_992.0..=9_007_199_254_740_992.0).contains(f)
            {
                format!("{}", f.round() as i64)
            } else {
                f.to_string()
            }
        }
        LuaValue::String(s) => s.to_str().map(|x| x.to_string()).unwrap_or_default(),
        other => format!("{other:?}"),
    }
}

pub(super) fn is_display_event(ev: &str) -> bool {
    matches!(ev.trim().to_ascii_lowercase().as_str(), "display" | "editdisplay")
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
                        "+=" | "-=" => {
                            let cur = vars
                                .get(var_name)
                                .and_then(|s| s.parse::<f64>().ok())
                                .unwrap_or(0.0);
                            let delta = val_str.parse::<f64>().unwrap_or(0.0);
                            let next = if op == "+=" { cur + delta } else { cur - delta };
                            vars.insert(var_name.to_string(), format_number(next));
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
    rebuild_triggers(items, &[])
        .into_iter()
        .enumerate()
        .filter_map(|(idx, trig)| {
            let obj = trig.as_object()?;
            let code = obj
                .get("effect")
                .and_then(|v| v.as_array())
                .and_then(|arr| arr.first())
                .and_then(|e| e.get("code"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if code.trim().is_empty() {
                return None;
            }
            let label = obj
                .get("comment")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    if idx == 0 {
                        "main".into()
                    } else {
                        format!("lua_{}", idx + 1)
                    }
                });
            let event = obj
                .get("type")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("start")
                .to_string();
            let conditions = obj
                .get("conditions")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            Some(GroupedLuaTrigger {
                label,
                event,
                conditions,
                code,
            })
        })
        .collect()
}

pub fn run_sandboxed_lua(
    doc: &WorkspaceDocument,
    event: &str,
    user_message: &str,
    input_text: &str,
    user_name: &str,
    vars: BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
) -> LuaRunOutput {
    run_sandboxed_lua_with_history(
        doc,
        event,
        user_message,
        input_text,
        user_name,
        vars,
        toggles,
        &[],
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_sandboxed_lua_with_history(
    doc: &WorkspaceDocument,
    event: &str,
    user_message: &str,
    input_text: &str,
    user_name: &str,
    vars: BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
    chat_history: &[SimChatMessage],
) -> LuaRunOutput {
    run_lua_turn(
        doc,
        LuaTurn {
            event,
            user_message,
            input_text,
            user_name,
            chat_history,
        },
        vars,
        toggles,
        &mut SimulationState::new(None),
    )
}

pub(crate) struct LuaTurn<'a> {
    pub event: &'a str,
    pub user_message: &'a str,
    pub input_text: &'a str,
    pub user_name: &'a str,
    pub chat_history: &'a [SimChatMessage],
}

pub(crate) fn run_lua_turn(
    doc: &WorkspaceDocument,
    turn: LuaTurn<'_>,
    mut vars: BTreeMap<String, String>,
    toggles: &BTreeMap<String, String>,
    simulation: &mut SimulationState,
) -> LuaRunOutput {
    let LuaTurn {
        event,
        user_message,
        input_text,
        user_name,
        chat_history,
    } = turn;
    let mut messages = Vec::new();
    if !chat_history.is_empty() {
        for msg in chat_history {
            let role = match msg.role.trim().to_ascii_lowercase().as_str() {
                "user" => "user",
                "assistant" | "char" | "bot" | "model" => "char",
                _ => "system",
            };
            messages.push((role.to_string(), msg.content.clone()));
        }
    } else if !doc.first_message.is_empty() {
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

    let state = LuaHostState {
        simulation: *simulation,
        char_name: doc.manifest.name.clone(),
        user_name: user_name.to_string(),
        description: doc.description.clone(),
        personality: doc.personality.clone(),
        scenario: doc.scenario.clone(),
        first_message: doc.first_message.clone(),
        background_html: doc.background_html.clone(),
        global_note: doc.global_note.clone(),
        event: event.to_string(),
        vars,
        toggles: toggles.clone(),
        messages,
        logs: Vec::new(),
        aborted: Arc::new(AtomicBool::new(false)),
    };

    let (final_state, run_res) =
        execute_vm(&runnable_chunks, event, user_message, input_text, state);
    if run_res.is_ok() {
        *simulation = final_state.simulation;
    }
    match run_res {
        Ok(next_text) => LuaRunOutput {
            text: next_text,
            vars: final_state.vars,
            logs: final_state.logs,
            traces,
            error: None,
        },
        Err(err) => LuaRunOutput {
            text: input_text.to_string(),
            vars: final_state.vars,
            logs: final_state.logs,
            traces,
            error: Some(err),
        },
    }
}

const LUA_VM_STACK_BYTES: usize = 16 * 1024 * 1024;
const LUA_VM_THREAD_THRESHOLD: usize = 1024;

fn execute_vm(
    chunks: &[(String, String)],
    event: &str,
    user_message: &str,
    input_text: &str,
    state: LuaHostState,
) -> (LuaHostState, Result<String, String>) {
    let total_bytes: usize = chunks.iter().map(|(_, c)| c.len()).sum();
    if total_bytes < LUA_VM_THREAD_THRESHOLD {
        return execute_vm_inner(chunks, event, user_message, input_text, state);
    }
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("uifumi-lua-vm".into())
            .stack_size(LUA_VM_STACK_BYTES)
            .spawn_scoped(scope, move || {
                execute_vm_inner(chunks, event, user_message, input_text, state)
            }) {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload)),
            Err(e) => (
                LuaHostState::default(),
                Err(format!("Lua VM 스레드 생성 실패: {e}")),
            ),
        }
    })
}

fn execute_vm_inner(
    chunks: &[(String, String)],
    event: &str,
    user_message: &str,
    input_text: &str,
    state: LuaHostState,
) -> (LuaHostState, Result<String, String>) {
    let stdlib = StdLib::TABLE | StdLib::STRING | StdLib::MATH | StdLib::UTF8 | StdLib::COROUTINE;
    let lua = match Lua::new_with(stdlib, LuaOptions::default()) {
        Ok(vm) => vm,
        Err(e) => return (state, Err(e.to_string())),
    };
    if let Err(e) = lua.set_memory_limit(LUA_MEMORY_LIMIT_BYTES) {
        return (state, Err(format!("Lua 메모리 제한 설정 실패: {e}")));
    }

    let step_counter = Arc::new(AtomicUsize::new(0));
    let aborted = Arc::clone(&state.aborted);
    let started = Instant::now();
    let step_clone = Arc::clone(&step_counter);
    let abort_clone = Arc::clone(&aborted);
    if let Err(e) = lua.set_global_hook(
        HookTriggers::new().every_nth_instruction(LUA_INSTRUCTION_STEP),
        move |_lua, _debug| {
            if abort_clone.load(Ordering::Relaxed) {
                return Err(mlua::Error::RuntimeError(
                    "Lua 실행 제한을 초과하여 중단되었습니다.".into(),
                ));
            }
            let count = step_clone.fetch_add(LUA_INSTRUCTION_STEP as usize, Ordering::Relaxed)
                + LUA_INSTRUCTION_STEP as usize;
            if count > LUA_MAX_INSTRUCTIONS {
                abort_clone.store(true, Ordering::Relaxed);
                return Err(mlua::Error::RuntimeError(
                    "Lua 실행 제한(2,000,000 명령어)을 초과했습니다 (무한 루프 의심)".into(),
                ));
            }
            if started.elapsed() > LUA_WALL_TIMEOUT {
                abort_clone.store(true, Ordering::Relaxed);
                return Err(mlua::Error::RuntimeError(
                    "Lua 실행 시간 제한(3초)을 초과했습니다.".into(),
                ));
            }
            Ok(VmState::Continue)
        },
    ) {
        return (state, Err(format!("Lua 실행 훅 설정 실패: {e}")));
    }

    lua.set_app_data(state);

    let run_res = run_vm_body(&lua, chunks, event, user_message, input_text);
    let final_state = lua.remove_app_data::<LuaHostState>().unwrap_or_default();
    if aborted.load(Ordering::Relaxed) && run_res.is_ok() {
        return (
            final_state,
            Err("Lua 실행 제한을 초과하여 중단되었습니다.".into()),
        );
    }
    (final_state, run_res)
}

fn harden_lua_globals(lua: &Lua) -> mlua::Result<()> {
    let globals = lua.globals();
    for dangerous in ["dofile", "loadfile", "collectgarbage", "warn"] {
        globals.set(dangerous, LuaValue::Nil)?;
    }

    // Text-only sandboxed `load(chunk, chunkname?, mode?, env?)` rejecting binary bytecode.
    globals.set(
        "load",
        lua.create_function(
            |lua,
             (chunk, chunkname, mode, env): (
                String,
                Option<String>,
                Option<String>,
                Option<Table>,
            )| {
                if let Some(ref m) = mode {
                    if m.contains('b') || !m.contains('t') {
                        return Ok((
                            LuaValue::Nil,
                            Some("바이너리 Lua 청크 로드는 허용되지 않습니다.".to_string()),
                        ));
                    }
                }
                if chunk.as_bytes().first() == Some(&0x1b) {
                    return Ok((
                        LuaValue::Nil,
                        Some("바이너리 Lua 청크 로드는 허용되지 않습니다.".to_string()),
                    ));
                }
                let mut builder = lua.load(chunk.as_str()).set_mode(ChunkMode::Text);
                if let Some(name) = chunkname {
                    builder = builder.set_name(name);
                }
                if let Some(env_tbl) = env {
                    builder = builder.set_environment(env_tbl);
                }
                match builder.into_function() {
                    Ok(func) => Ok((LuaValue::Function(func), None)),
                    Err(e) => Ok((LuaValue::Nil, Some(e.to_string()))),
                }
            },
        )?,
    )?;

    // Route coroutine.create through mlua::Lua::create_thread so set_global_hook attaches to every coroutine.
    if let Ok(coro) = globals.get::<Table>("coroutine") {
        coro.set(
            "create",
            lua.create_function(|lua, func: Function| lua.create_thread(func))?,
        )?;
    }
    Ok(())
}

fn run_vm_body(
    lua: &Lua,
    chunks: &[(String, String)],
    event: &str,
    user_message: &str,
    input_text: &str,
) -> Result<String, String> {
    harden_lua_globals(lua).map_err(|e| e.to_string())?;
    host_api::register_risu_host_api(lua).map_err(|e| e.to_string())?;
    let simulation = host_api::state_ref(lua).map_err(|e| e.to_string())?.simulation;
    let random_state: Function = lua
        .load(include_str!("runtime.lua"))
        .set_mode(ChunkMode::Text)
        .set_name("uifumi:runtime")
        .call((
            simulation.seed as i64,
            simulation.lua_rng as i64,
            simulation.unix_time,
        ))
        .map_err(|e| e.to_string())?;

    let prelude = r#"
__callbacks = { editRequest = {}, editDisplay = {}, editInput = {}, editOutput = {} }
if coroutine and coroutine.create and coroutine.resume then
  local _create = coroutine.create
  local _resume = coroutine.resume
  coroutine.wrap = function(fn)
    local co = _create(fn)
    return function(...)
      local results = { _resume(co, ...) }
      if not results[1] then error(results[2]) end
      return table.unpack(results, 2)
    end
  end
end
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
        .set_mode(ChunkMode::Text)
        .set_name("uifumi:prelude")
        .exec()
        .map_err(|e| e.to_string())?;

    for (label, code) in chunks {
        lua.load(code.as_str())
            .set_mode(ChunkMode::Text)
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

    let next_rng: i64 = random_state.call(()).map_err(|e| e.to_string())?;
    host_api::state_mut(lua).map_err(|e| e.to_string())?.simulation.lua_rng = next_rng as u64;
    Ok(current_text)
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
  local decoded = json.decode('{"missing":null,"ok":true}')
  setChatVar(id, 'null_is_nil', tostring(decoded.missing == nil))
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
            "서진",
            vars,
            &BTreeMap::new(),
        );
        assert!(out.error.is_none(), "lua error: {:?}", out.error);
        assert_eq!(out.vars.get("hp").map(String::as_str), Some("85"));
        assert_eq!(out.vars.get("null_is_nil").map(String::as_str), Some("true"));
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
                    content: "-- function onOutput() end\nsetChatVar('id', 'hp', '999')".into(),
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

        let out = run_sandboxed_lua(
            &doc,
            "editdisplay",
            "",
            "hello",
            "User",
            vars,
            &BTreeMap::new(),
        );
        assert!(out.error.is_none());
        assert_eq!(out.vars.get("hp").map(String::as_str), Some("50"));
        assert_eq!(out.vars.get("turn").map(String::as_str), Some("3"));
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

    #[test]
    fn multiturn_chat_history_feeds_lua_host_api_and_chatindex_condition() {
        use crate::simulate::SimChatMessage;
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            lua_triggers: vec![LuaTriggerItem {
                id: "hist".into(),
                trigger_id: "hist".into(),
                name: "history_probe".into(),
                event: "display".into(),
                conditions: vec![json!({
                    "type": "chatindex",
                    "operator": ">=",
                    "value": "3"
                })],
                content: r#"
                    local len = getChatLength('id')
                    local full = getFullChat('id')
                    local last_u = getUserLastMessage('id')
                    setChatVar('id', 'seen_len', tostring(len))
                    setChatVar('id', 'seen_full', tostring(#full))
                    setChatVar('id', 'seen_last', tostring(last_u))
                "#
                .into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let history = vec![
            SimChatMessage {
                role: "user".into(),
                content: "Turn 1".into(),
            },
            SimChatMessage {
                role: "assistant".into(),
                content: "Turn 2".into(),
            },
        ];

        let out = run_sandboxed_lua_with_history(
            &doc,
            "editdisplay",
            "Turn 3",
            "hello",
            "User",
            BTreeMap::new(),
            &BTreeMap::new(),
            &history,
        );
        assert!(out.error.is_none(), "lua error: {:?}", out.error);
        assert_eq!(out.vars.get("seen_len").map(String::as_str), Some("3"));
        assert_eq!(out.vars.get("seen_full").map(String::as_str), Some("3"));
        assert_eq!(out.vars.get("seen_last").map(String::as_str), Some("Turn 3"));
    }

    #[test]
    fn allows_byte_scan_over_large_html_display_payload() {
        let payload = "<div class=\"card\"><span>[SCENE:hall]</span></div>\n".repeat(600);
        assert!(payload.len() >= 30_000);
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            lua_triggers: vec![LuaTriggerItem {
                id: "scan".into(),
                trigger_id: "scan".into(),
                name: "wire_scanner".into(),
                event: "start".into(),
                content: r#"
                    listenEdit('editDisplay', function(id, data)
                        local count = 0
                        for i = 1, #data do
                            local b = data:byte(i)
                            if b == 60 or b == 91 then
                                count = count + 1
                            end
                        end
                        return data .. '<!--tags=' .. tostring(count) .. '-->'
                    end)
                "#
                .into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let out = run_sandboxed_lua(
            &doc,
            "editdisplay",
            "",
            &payload,
            "User",
            BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(out.error.is_none(), "lua error: {:?}", out.error);
        assert!(out.text.ends_with("<!--tags=3000-->"));
    }
}
