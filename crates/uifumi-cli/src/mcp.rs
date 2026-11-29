use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    path::Path,
};
use uifumi_core::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset, import_asset_files,
        list_workspace_assets, optimize_assets_webp, rename_workspace_asset,
    },
    danbooru::{search_tags, validate_tags},
    diagnose::diagnose_workspace,
    doctor::{verify_archive_roundtrip, verify_workspace_roundtrip},
    refactor::rename_workspace_variable,
    simulate::{simulate_workspace, SimulateRequest},
    workspace::{pack_from_dir, unpack_to_dir},
};

fn tool_definitions() -> Value {
    json!([
        {
            "name": "risu_unpack",
            "description": ".charx / .risum / .risup / PNG·JSON 캐릭터 카드를 평문 공방 폴더로 무손실 해체하고 왕복 무결성을 검증합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_path": { "type": "string", "description": "원본 아카이브 절대 경로" },
                    "target_dir": { "type": "string", "description": "해체할 공방 폴더 절대 경로" }
                },
                "required": ["source_path", "target_dir"]
            }
        },
        {
            "name": "risu_pack",
            "description": "평문 공방 폴더를 검증 후 .charx / .risum / .risup 아카이브로 제본합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_dir": { "type": "string", "description": "공방 폴더 절대 경로" },
                    "output_path": { "type": "string", "description": "출력 아카이브 절대 경로" }
                },
                "required": ["workspace_dir", "output_path"]
            }
        },
        {
            "name": "risu_diagnose",
            "description": "공방 정적 진단(CBS·Lua AST·정규식·에셋·변수), 무손실 왕복 점검(roundtrip), 또는 변수명 전역 일괄 변경(rename_variable)을 수행합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_dir": { "type": "string", "description": "공방 폴더 절대 경로" },
                    "action": { "type": "string", "enum": ["diagnose", "roundtrip", "rename_variable"] },
                    "archive_path": { "type": "string", "description": "roundtrip 검증할 아카이브 절대 경로 (생략 시 workspace_dir 검증)" },
                    "old_name": { "type": "string", "description": "rename_variable 기존 변수명" },
                    "new_name": { "type": "string", "description": "rename_variable 새 변수명" }
                },
                "required": ["workspace_dir"]
            }
        },
        {
            "name": "risu_simulate",
            "description": "샌드박스 Lua 트리거, 로어북 활성화, 1·2차 CBS 치환, 정규식 변환 결과와 추정 토큰 수를 시뮬레이션합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_dir": { "type": "string", "description": "공방 폴더 절대 경로" },
                    "message": { "type": "string", "description": "유저 입력 메시지" },
                    "mode": { "type": "string", "description": "정규식 모드 (editdisplay | editoutput | editinput | editprocess)" },
                    "variables": { "type": "object", "description": "변수 오버라이드 맵" },
                    "toggles": { "type": "object", "description": "토글 오버라이드 맵" },
                    "input_text": { "type": "string", "description": "변환 대상 원문 (생략 시 첫 메시지)" },
                    "run_lua": { "type": "boolean", "description": "샌드박스 Lua 트리거 실행 여부 (기본 true)" },
                    "lua_event": { "type": "string", "description": "Lua 실행 이벤트 오버라이드 (start | input | output | display)" }
                },
                "required": ["workspace_dir"]
            }
        },
        {
            "name": "risu_assets",
            "description": "공방 에셋 목록 조회, 이미지 입고, 이름 변경(본문 참조 자동 갱신), 삭제, 일괄 WebP 최적화(아이콘 보호 및 참조 갱신), 출력식 마법사 분석 및 적용을 수행합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_dir": { "type": "string", "description": "공방 폴더 절대 경로" },
                    "action": { "type": "string", "enum": ["list", "optimize_webp", "analyze_wizard", "apply_wizard", "import", "rename", "delete"] },
                    "target": { "type": "string", "enum": ["global_note", "lorebook"] },
                    "source_paths": { "type": "array", "items": { "type": "string" } },
                    "convert_webp": { "type": "boolean" },
                    "rel_path": { "type": "string" },
                    "new_name": { "type": "string" }
                },
                "required": ["workspace_dir", "action"]
            }
        },
        {
            "name": "danbooru_tag",
            "description": "내장 Danbooru 태그 사전으로 태그를 검색하거나 유효성을 검증합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["search", "validate"] },
                    "query": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "category": { "type": "string" },
                    "limit": { "type": "integer" }
                },
                "required": ["action"]
            }
        }
    ])
}

fn call_tool(name: &str, args: &Value) -> Result<Value, String> {
    let str_arg = |key: &str| -> Result<&str, String> {
        args.get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("필수 인자가 누락되었습니다: {key}"))
    };

    match name {
        "risu_unpack" => {
            let src = Path::new(str_arg("source_path")?);
            let dst = Path::new(str_arg("target_dir")?);
            let summary = unpack_to_dir(src, dst).map_err(|e| e.to_string())?;
            let roundtrip = verify_archive_roundtrip(src).ok();
            let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
            if let (Some(obj), Some(rt)) = (val.as_object_mut(), roundtrip) {
                obj.insert("roundtrip_ok".into(), Value::Bool(rt.ok));
                obj.insert(
                    "roundtrip_drifts".into(),
                    serde_json::to_value(&rt.drifts).unwrap_or_else(|_| json!([])),
                );
            }
            Ok(val)
        }
        "risu_pack" => {
            let ws = Path::new(str_arg("workspace_dir")?);
            let dst = Path::new(str_arg("output_path")?);
            let out = pack_from_dir(ws, dst).map_err(|e| e.to_string())?;
            serde_json::to_value(out).map_err(|e| e.to_string())
        }
        "risu_diagnose" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("diagnose");
            match action {
                "diagnose" => {
                    let ws = Path::new(str_arg("workspace_dir")?);
                    let out = diagnose_workspace(ws).map_err(|e| e.to_string())?;
                    serde_json::to_value(out).map_err(|e| e.to_string())
                }
                "roundtrip" => {
                    let report = if let Some(ap) = args
                        .get("archive_path")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                    {
                        verify_archive_roundtrip(Path::new(ap)).map_err(|e| e.to_string())?
                    } else {
                        let ws = Path::new(str_arg("workspace_dir")?);
                        verify_workspace_roundtrip(ws).map_err(|e| e.to_string())?
                    };
                    serde_json::to_value(report).map_err(|e| e.to_string())
                }
                "rename_variable" => {
                    let ws = Path::new(str_arg("workspace_dir")?);
                    let old_name = str_arg("old_name")?;
                    let new_name = str_arg("new_name")?;
                    let report = rename_workspace_variable(ws, old_name, new_name)
                        .map_err(|e| e.to_string())?;
                    serde_json::to_value(report).map_err(|e| e.to_string())
                }
                other => Err(format!("지원하지 않는 진단 액션입니다: {other}")),
            }
        }
        "risu_simulate" => {
            let ws = Path::new(str_arg("workspace_dir")?);
            let mut variables = BTreeMap::new();
            if let Some(obj) = args.get("variables").and_then(|v| v.as_object()) {
                for (k, v) in obj {
                    variables.insert(
                        k.clone(),
                        v.as_str()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| v.to_string()),
                    );
                }
            }
            let mut toggles = BTreeMap::new();
            if let Some(obj) = args.get("toggles").and_then(|v| v.as_object()) {
                for (k, v) in obj {
                    toggles.insert(
                        k.clone(),
                        v.as_str()
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| v.to_string()),
                    );
                }
            }
            let req = SimulateRequest {
                message: args
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                mode: args
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .unwrap_or("editdisplay")
                    .to_string(),
                user_name: args
                    .get("user_name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("User")
                    .to_string(),
                variables,
                toggles,
                input_text: args
                    .get("input_text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                run_lua: args
                    .get("run_lua")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                lua_event: args
                    .get("lua_event")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
            };
            let out = simulate_workspace(ws, &req).map_err(|e| e.to_string())?;
            serde_json::to_value(out).map_err(|e| e.to_string())
        }
        "risu_assets" => {
            let ws = Path::new(str_arg("workspace_dir")?);
            let action = str_arg("action")?;
            match action {
                "list" => serde_json::to_value(
                    list_workspace_assets(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "optimize_webp" => serde_json::to_value(
                    optimize_assets_webp(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "analyze_wizard" => serde_json::to_value(
                    analyze_asset_wizard(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "apply_wizard" => {
                    let target = args
                        .get("target")
                        .and_then(|v| v.as_str())
                        .unwrap_or("global_note");
                    let block = apply_asset_wizard(ws, target, None).map_err(|e| e.to_string())?;
                    Ok(json!({ "applied": true, "target": target, "block": block }))
                }
                "import" => {
                    let paths: Vec<String> = args
                        .get("source_paths")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let convert = args
                        .get("convert_webp")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let subdir = args
                        .get("subdir")
                        .and_then(|v| v.as_str())
                        .unwrap_or("other");
                    serde_json::to_value(
                        import_asset_files(ws, &paths, subdir, convert)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())
                }
                "rename" => {
                    let rel = str_arg("rel_path")?;
                    let new_name = str_arg("new_name")?;
                    let report =
                        rename_workspace_asset(ws, rel, new_name).map_err(|e| e.to_string())?;
                    serde_json::to_value(report).map_err(|e| e.to_string())
                }
                "delete" => {
                    let rel = str_arg("rel_path")?;
                    delete_workspace_asset(ws, rel).map_err(|e| e.to_string())?;
                    Ok(json!({ "deleted": true, "path": rel }))
                }
                other => Err(format!("지원하지 않는 에셋 액션입니다: {other}")),
            }
        }
        "danbooru_tag" => {
            let action = str_arg("action")?;
            match action {
                "search" => {
                    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                    let category = args.get("category").and_then(|v| v.as_str());
                    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                    serde_json::to_value(search_tags(query, category, limit))
                        .map_err(|e| e.to_string())
                }
                "validate" => {
                    let tags: Vec<String> = args
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                                .collect()
                        })
                        .unwrap_or_default();
                    serde_json::to_value(validate_tags(&tags)).map_err(|e| e.to_string())
                }
                other => Err(format!("지원하지 않는 단부루 액션입니다: {other}")),
            }
        }
        _ => Err(format!("등록되지 않은 도구입니다: {name}")),
    }
}

pub fn run_stdio_server() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);

        if id.is_none() {
            continue;
        }
        let id_val = id.unwrap();

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "uifumi",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "ping" => json!({ "jsonrpc": "2.0", "id": id_val, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match call_tool(tool_name, &args) {
                    Ok(payload) => json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&payload).unwrap()
                            }],
                            "structuredContent": payload
                        }
                    }),
                    Err(msg) => json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": msg }]
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": {
                    "code": -32601,
                    "message": format!("지원하지 않는 메서드입니다: {method}")
                }
            }),
        };

        writeln!(stdout, "{}", serde_json::to_string(&response).unwrap())?;
        stdout.flush()?;
    }

    Ok(())
}
