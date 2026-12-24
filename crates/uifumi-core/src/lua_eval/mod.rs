mod host_api;

pub(crate) use host_api::parse_local_lorebook_items;

use crate::{
    lua_analysis::registers_lua_callbacks,
    simulate::{cbs_eval::format_number, SimChatMessage, SimulationState},
    workspace::{rebuild_triggers, LorebookItem, LuaTriggerItem, WorkspaceDocument},
};
use mlua::{
    chunk::ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value as LuaValue,
    VmState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const LUA_MEMORY_LIMIT_BYTES: usize = 192 * 1024 * 1024;
const LUA_INSTRUCTION_STEP: u32 = 10_000;
const LUA_MAX_INSTRUCTIONS: usize = 50_000_000;
const LUA_WALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct TriggerTrace {
    pub name: String,
    pub event: String,
    pub executed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LuaChatMessage {
    pub role: String,
    pub data: String,
    pub id: Option<String>,
    pub time: Option<i64>,
}

#[derive(Default)]
pub(super) struct LuaHostState {
    pub simulation: SimulationState,
    pub char_name: String,
    pub user_name: String,
    pub persona: String,
    pub character_image: String,
    pub description: String,
    pub personality: String,
    pub scenario: String,
    pub first_message: String,
    pub alternate_greetings: Vec<String>,
    pub active_greeting: Option<String>,
    pub fm_index: i64,
    pub asset_names: Vec<String>,
    pub jailbreak: String,
    pub jailbreak_toggle: bool,
    pub background_html: String,
    pub global_note: String,
    pub lorebook: Vec<LorebookItem>,
    pub event: String,
    pub default_vars: BTreeMap<String, String>,
    pub vars: BTreeMap<String, String>,
    pub toggles: BTreeMap<String, String>,
    pub messages: Vec<LuaChatMessage>,
    pub logs: Vec<String>,
    pub llm_mock: Option<String>,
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
    default_vars: &BTreeMap<String, String>,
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
                let actual = vars
                    .get(var_name)
                    .or_else(|| default_vars.get(var_name))
                    .map(|s| s.as_str())
                    .unwrap_or("");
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
    default_vars: &BTreeMap<String, String>,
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
        if let Err(reason) =
            eval_trigger_conditions(conditions, vars, default_vars, chat_len, user_msg)
        {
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
                                .or_else(|| default_vars.get(var_name))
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
    let default_vars = crate::diagnose_rules::parse_risu_variables(&doc.variables);
    run_lua_turn(
        doc,
        LuaTurn {
            event,
            user_message,
            input_text,
            user_name,
            persona: "",
            chat_history,
            llm_mock: None,
            active_greeting: None,
            fm_index: -1,
            default_vars: &default_vars,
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
    pub persona: &'a str,
    pub chat_history: &'a [SimChatMessage],
    pub llm_mock: Option<&'a str>,
    pub active_greeting: Option<&'a str>,
    pub fm_index: i64,
    pub default_vars: &'a BTreeMap<String, String>,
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
        persona,
        chat_history,
        llm_mock,
        active_greeting,
        fm_index,
        default_vars,
    } = turn;
    let effective_greeting = active_greeting.unwrap_or(doc.first_message.as_str());
    let mut messages = Vec::new();
    if !chat_history.is_empty() {
        for (idx, msg) in chat_history.iter().enumerate() {
            let role = match msg.role.trim().to_ascii_lowercase().as_str() {
                "user" => "user",
                "assistant" | "char" | "bot" | "model" => "char",
                _ => "system",
            };
            let id = msg
                .id
                .clone()
                .filter(|s| !s.is_empty())
                .or_else(|| Some(format!("sim-msg-{}", idx + 1)));
            messages.push(LuaChatMessage {
                role: role.to_string(),
                data: msg.content.clone(),
                id,
                time: msg.time,
            });
        }
    } else if !effective_greeting.is_empty() {
        messages.push(LuaChatMessage {
            role: "char".to_string(),
            data: effective_greeting.to_string(),
            id: Some("sim-msg-1".to_string()),
            time: None,
        });
    }
    if !user_message.is_empty() {
        let next_idx = messages.len() + 1;
        messages.push(LuaChatMessage {
            role: "user".to_string(),
            data: user_message.to_string(),
            id: Some(format!("sim-msg-{next_idx}")),
            time: None,
        });
    }

    let mut traces = Vec::new();
    apply_non_lua_triggers(
        &doc.trigger_scripts,
        event,
        messages.len(),
        user_message,
        &mut vars,
        default_vars,
        &mut traces,
    );

    let all_groups = collect_trigger_groups(&doc.lua_triggers);
    let mut runnable_chunks: Vec<(String, String)> = Vec::new();

    for grp in all_groups {
        if let Err(reason) = eval_trigger_conditions(
            &grp.conditions,
            &vars,
            default_vars,
            messages.len(),
            user_message,
        ) {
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
        persona: persona.to_string(),
        character_image: doc
            .assets
            .first()
            .map(|a| a.name.clone())
            .unwrap_or_default(),
        description: doc.description.clone(),
        personality: doc.personality.clone(),
        scenario: doc.scenario.clone(),
        first_message: doc.first_message.clone(),
        alternate_greetings: doc.greetings.iter().map(|g| g.content.clone()).collect(),
        active_greeting: active_greeting.map(str::to_string),
        fm_index,
        asset_names: doc.assets.iter().map(|a| a.name.clone()).collect(),
        jailbreak: if doc.kind == crate::workspace::ArtifactKind::Risup {
            doc.first_message.clone()
        } else {
            String::new()
        },
        jailbreak_toggle: doc.kind == crate::workspace::ArtifactKind::Risup
            && !doc.first_message.is_empty(),
        background_html: doc.background_html.clone(),
        global_note: doc.global_note.clone(),
        lorebook: doc.lorebook.clone(),
        event: event.to_string(),
        default_vars: default_vars.clone(),
        vars,
        toggles: toggles.clone(),
        messages,
        logs: Vec::new(),
        llm_mock: llm_mock.map(str::to_string),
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
                    "Lua 실행 제한(50,000,000 명령어)을 초과했습니다 (무한 루프 의심)".into(),
                ));
            }
            if started.elapsed() > LUA_WALL_TIMEOUT {
                abort_clone.store(true, Ordering::Relaxed);
                return Err(mlua::Error::RuntimeError(
                    "Lua 실행 시간 제한(30초)을 초과했습니다.".into(),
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
local function __awaitable(v)
  if type(v) ~= 'table' then return v end
  return setmetatable(v, { __index = { await = function(self) return self end } })
end
local function __promise(v)
  return { await = function() return v end }
end
function LLM(id, prompt, multimodal, options)
  return __awaitable({ success = true, result = __uifumi_model('LLM', prompt) })
end
function axLLM(id, prompt, multimodal, options)
  return __awaitable({ success = true, result = __uifumi_model('axLLM', prompt) })
end
function simpleLLM(id, prompt)
  return __awaitable({ success = true, result = __uifumi_model('simpleLLM', prompt) })
end
function sleep(id, ms) return __promise(nil) end
function getCharacterImage(id) return __promise(__uifumi_charImage()) end
function getPersonaImage(id) return __promise('') end
function hash(id, value) return __promise(__uifumi_hash(value)) end
function getTokens(id, value) return __promise(__uifumi_getTokens(value)) end
function loadLoreBooks(id, reserve) return __promise(__uifumi_loadLoreBooks(id, reserve)) end
function upsertLocalLoreBook(id, name, content, options)
  return __promise(__uifumi_upsertLocalLoreBook(id, name, content, options))
end
function alertInput(id, value, defaultValue) return __promise(__uifumi_interact('alertInput', value, defaultValue)) end
function alertSelect(id, value) return __promise(__uifumi_interact('alertSelect', value)) end
function alertConfirm(id, value) return __promise(__uifumi_interact('alertConfirm', value)) end
function getChatMain(id, index) return json.encode(getChat(id, index)) end
function getFullChatMain(id) return json.encode(getFullChat(id)) end
function getRecentChatsMain(id, count) return json.encode(getRecentChats(id, count)) end
function setFullChatMain(id, value) setFullChat(id, json.decode(value)) end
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

    let hook_fn_name: Option<String> = match norm_ev.as_str() {
        "start" => Some("onStart".into()),
        "input" | "editinput" => Some("onInput".into()),
        "output" | "editoutput" => Some("onOutput".into()),
        "button" => Some("onButtonClick".into()),
        "form" => Some("onFormSubmit".into()),
        "manual" if !user_message.trim().is_empty() => Some(user_message.trim().to_string()),
        _ => None,
    };

    if let Some(ref fn_name) = hook_fn_name {
        if let Ok(func) = globals.get::<Function>(fn_name.as_str()) {
            let arg = if norm_ev.contains("input")
                || (matches!(norm_ev.as_str(), "button" | "form") && !user_message.is_empty())
            {
                user_message
            } else {
                current_text.as_str()
            };
            let ret = if norm_ev == "form" {
                func.call::<LuaValue>((trigger_id, arg, "{}"))
                    .map_err(|e| format!("[{fn_name}] {e}"))?
            } else {
                func.call::<LuaValue>((trigger_id, arg))
                    .map_err(|e| format!("[{fn_name}] {e}"))?
            };
            if matches!(ret, LuaValue::Boolean(false)) {
                if let Ok(mut g) = host_api::state_mut(lua) {
                    if g.logs.len() < 1_000 {
                        g.logs.push("[effect] stopChat".into());
                    }
                }
            }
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
        if cb_key == "editRequest" {
            let mut has_cb = false;
            let (mut req_tbl, was_json_array) =
                build_edit_request_table(lua, &current_text, user_message)
                    .map_err(|e| e.to_string())?;
            for pair in callbacks.sequence_values::<Function>() {
                has_cb = true;
                let cb = pair.map_err(|e| e.to_string())?;
                let meta_tbl = lua.create_table().map_err(|e| e.to_string())?;
                let next_val: LuaValue = cb
                    .call((trigger_id, req_tbl.clone(), meta_tbl))
                    .map_err(|e| format!("[listenEdit:{cb_key}] {e}"))?;
                match next_val {
                    LuaValue::Table(tbl) => {
                        req_tbl = tbl;
                    }
                    LuaValue::String(s) => {
                        if let Ok(st) = s.to_str() {
                            current_text = st.to_string();
                        }
                    }
                    _ => {}
                }
            }
            if has_cb {
                if let Some(serialized) =
                    extract_edit_request_table(lua, &req_tbl, was_json_array)
                        .map_err(|e| e.to_string())?
                {
                    current_text = serialized;
                }
            }
        } else {
            for pair in callbacks.sequence_values::<Function>() {
                let cb = pair.map_err(|e| e.to_string())?;
                let meta_tbl = lua.create_table().map_err(|e| e.to_string())?;
                let next_val: LuaValue = cb
                    .call((trigger_id, current_text.as_str(), meta_tbl))
                    .map_err(|e| format!("[listenEdit:{cb_key}] {e}"))?;
                if let LuaValue::String(s) = next_val {
                    if let Ok(st) = s.to_str() {
                        current_text = st.to_string();
                    }
                }
            }
        }
    }

    let next_rng: i64 = random_state.call(()).map_err(|e| e.to_string())?;
    host_api::state_mut(lua).map_err(|e| e.to_string())?.simulation.lua_rng = next_rng as u64;
    Ok(current_text)
}

fn map_internal_role_to_request(role: &str) -> &'static str {
    match role.trim().to_ascii_lowercase().as_str() {
        "user" => "user",
        "char" | "assistant" | "bot" | "model" => "assistant",
        _ => "system",
    }
}

fn map_request_role_to_internal(role: &str) -> &'static str {
    match role.trim().to_ascii_lowercase().as_str() {
        "user" => "user",
        "assistant" | "char" | "bot" | "model" => "char",
        _ => "system",
    }
}

fn build_edit_request_table(
    lua: &Lua,
    current_text: &str,
    user_message: &str,
) -> mlua::Result<(Table, bool)> {
    if current_text.trim_start().starts_with('[') {
        if let Ok(arr) = serde_json::from_str::<Vec<JsonValue>>(current_text) {
            if !arr.is_empty()
                && arr
                    .iter()
                    .all(|v| v.as_object().is_some_and(|o| o.contains_key("content") || o.contains_key("data")))
            {
                let tbl = lua.create_table()?;
                for (i, item) in arr.iter().enumerate() {
                    let obj = item.as_object().expect("checked object");
                    let role = obj
                        .get("role")
                        .and_then(JsonValue::as_str)
                        .unwrap_or("user");
                    let content = obj
                        .get("content")
                        .or_else(|| obj.get("data"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let entry = lua.create_table()?;
                    entry.set("role", map_internal_role_to_request(role))?;
                    entry.set("content", content)?;
                    tbl.set(i + 1, entry)?;
                }
                return Ok((tbl, true));
            }
        }
    }

    let g = host_api::state_ref(lua)?;
    let tbl = lua.create_table()?;
    let mut idx = 1usize;
    if g.messages.is_empty() {
        let entry = lua.create_table()?;
        entry.set("role", "user")?;
        entry.set("content", current_text)?;
        tbl.set(idx, entry)?;
    } else {
        if !current_text.is_empty()
            && current_text != user_message
            && g.messages.iter().all(|m| m.data != current_text)
        {
            let entry = lua.create_table()?;
            entry.set("role", "system")?;
            entry.set("content", current_text)?;
            tbl.set(idx, entry)?;
            idx += 1;
        }
        for msg in &g.messages {
            let entry = lua.create_table()?;
            entry.set("role", map_internal_role_to_request(&msg.role))?;
            entry.set("content", msg.data.as_str())?;
            tbl.set(idx, entry)?;
            idx += 1;
        }
    }
    Ok((tbl, false))
}

fn extract_edit_request_table(
    lua: &Lua,
    req_tbl: &Table,
    was_json_array: bool,
) -> mlua::Result<Option<String>> {
    let mut extracted: Vec<(String, String)> = Vec::new();
    for item in req_tbl.sequence_values::<Table>() {
        let Ok(entry) = item else {
            return Ok(None);
        };
        let role = entry
            .get::<String>("role")
            .unwrap_or_else(|_| "user".into());
        let content = entry
            .get::<String>("content")
            .or_else(|_| entry.get::<String>("data"))
            .unwrap_or_default();
        extracted.push((role, content));
    }
    {
        let mut g = host_api::state_mut(lua)?;
        g.messages = extracted
            .iter()
            .map(|(r, c)| LuaChatMessage {
                role: map_request_role_to_internal(r).to_string(),
                data: c.clone(),
                id: None,
                time: None,
            })
            .collect();
    }
    if was_json_array {
        let json_items: Vec<JsonValue> = extracted
            .into_iter()
            .map(|(role, content)| json!({ "role": role, "content": content }))
            .collect();
        return Ok(serde_json::to_string(&json_items).ok());
    }
    if extracted.len() == 1 {
        return Ok(Some(extracted[0].1.clone()));
    }
    Ok(Some(
        extracted
            .into_iter()
            .map(|(r, c)| format!("[{r}] {c}"))
            .collect::<Vec<_>>()
            .join("\n"),
    ))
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
                ..Default::default()
            },
            SimChatMessage {
                role: "assistant".into(),
                content: "Turn 2".into(),
                ..Default::default()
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

    #[test]
    fn verbose_logs_cap_without_crashing_and_uimori_promise_and_chat_apis_work() {
        use crate::workspace::AssetEntry;

        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            manifest: WorkspaceManifest {
                name: "우이".into(),
                ..Default::default()
            },
            assets: vec![AssetEntry {
                aliases: Vec::new(),
                path: "assets/icon.png".into(),
                name: "hero_icon".into(),
                ext: "png".into(),
                size_bytes: 128,
                is_icon: true,
            }],
            lorebook: vec![LorebookItem {
                id: "l1".into(),
                comment: "WorldRule".into(),
                keys: "world".into(),
                content: "Leader={{char}}".into(),
                always_active: true,
                ..Default::default()
            }],
            lua_triggers: vec![LuaTriggerItem {
                id: "uimori_compat".into(),
                trigger_id: "uimori_compat".into(),
                name: "compat".into(),
                event: "output".into(),
                content: r#"
                    function onOutput(id, text)
                        for i = 1, 1500 do
                            print("spam_" .. tostring(i))
                        end
                        logMain("after_cap")
                        sleep(id, 10):await()
                        local img = getCharacterImage(id):await()
                        local digest = hash(id, "abc"):await()
                        local tok = getTokens(id, "안녕하세요 우이후미"):await()
                        local ok = upsertLocalLoreBook(id, "DynamicNote", "User={{user}}", { keys = { "dyn", "note" }, alwaysActive = true }):await()
                        local loaded = loadLoreBooks(id, 0):await()
                        local found = getLoreBooks(id, "DynamicNote")
                        addChat(id, "user", "first")
                        addChat(id, "char", "second")
                        insertChat(id, 1, "user", "inserted")
                        local recent = getRecentChats(id, 2)
                        removeChat(id, 0)
                        setChatVar(id, "img", img)
                        setChatVar(id, "digest_prefix", string.sub(digest, 1, 8))
                        setChatVar(id, "tok_pos", tostring(type(tok) == "number" and tok > 0))
                        setChatVar(id, "upsert_ok", tostring(ok))
                        setChatVar(id, "loaded_count", tostring(#loaded))
                        setChatVar(id, "found_content", found[1] and found[1].content or "")
                        setChatVar(id, "recent_first", recent[1] and recent[1].data or "")
                        setChatVar(id, "final_chat_len", tostring(getChatLength(id)))
                    end
                "#
                .into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let out = run_sandboxed_lua(
            &doc,
            "output",
            "",
            "reply",
            "재연",
            BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(out.error.is_none(), "unexpected lua error: {:?}", out.error);
        assert_eq!(out.logs.len(), 1_000, "logs should cap cleanly at 1,000");
        assert_eq!(out.vars.get("img").map(String::as_str), Some("hero_icon"));
        assert_eq!(
            out.vars.get("digest_prefix").map(String::as_str),
            Some("ba7816bf")
        );
        assert_eq!(out.vars.get("tok_pos").map(String::as_str), Some("true"));
        assert_eq!(out.vars.get("upsert_ok").map(String::as_str), Some("true"));
        assert_eq!(out.vars.get("loaded_count").map(String::as_str), Some("2"));
        assert_eq!(
            out.vars.get("found_content").map(String::as_str),
            Some("User=재연")
        );
        assert_eq!(
            out.vars.get("recent_first").map(String::as_str),
            Some("inserted")
        );
        assert_eq!(
            out.vars.get("final_chat_len").map(String::as_str),
            Some("2")
        );
    }

    #[test]
    fn edit_request_passes_message_array_table_to_listen_edit_callbacks() {
        let doc = WorkspaceDocument {
            kind: ArtifactKind::Charx,
            first_message: "반가워요!".into(),
            lua_triggers: vec![LuaTriggerItem {
                id: "req_hook".into(),
                trigger_id: "req_hook".into(),
                name: "edit_req".into(),
                event: "start".into(),
                content: r#"
                    listenEdit('editRequest', function(id, messages)
                        messages[#messages].content = messages[#messages].content .. ' [TAGGED]'
                        table.insert(messages, 1, { role = 'system', content = 'SYSTEM_RULE' })
                        setChatVar(id, 'msg_count', tostring(#messages))
                        return messages
                    end)
                "#
                .into(),
                ..Default::default()
            }],
            ..Default::default()
        };

        let out = run_sandboxed_lua(
            &doc,
            "editrequest",
            "상태창 열어줘",
            "반가워요!",
            "User",
            BTreeMap::new(),
            &BTreeMap::new(),
        );
        assert!(out.error.is_none(), "editRequest failed: {:?}", out.error);
        assert_eq!(out.vars.get("msg_count").map(String::as_str), Some("3"));
        assert!(out.text.contains("[system] SYSTEM_RULE"));
        assert!(out.text.contains("[user] 상태창 열어줘 [TAGGED]"));
    }
}
