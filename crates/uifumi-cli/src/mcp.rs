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
    doctor::{
        verify_archive_roundtrip, verify_unpacked_roundtrip, verify_workspace_roundtrip,
    },
    refactor::rename_workspace_variable,
    simulate::{simulate_workspace, SimulateRequest},
    workspace::{pack_from_dir, unpack_to_dir},
};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    match requested {
        Some(ver) => SUPPORTED_PROTOCOL_VERSIONS
            .iter()
            .copied()
            .find(|&supported| supported == ver)
            .unwrap_or(LATEST_PROTOCOL_VERSION),
        None => DEFAULT_PROTOCOL_VERSION,
    }
}

fn supports_structured_content(version: &str) -> bool {
    version >= "2025-06-18"
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "risu_unpack",
            "description": ".charx / .risum / .risup / PNG·JSON 캐릭터 카드를 평문 공방 폴더로 무손실 해체하고 선택적으로 왕복 무결성을 검증합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "source_path": { "type": "string", "description": "원본 아카이브 절대 경로" },
                    "target_dir": { "type": "string", "description": "해체할 공방 폴더 절대 경로" },
                    "verify": { "type": "boolean", "description": "해체 후 아카이브 왕복 무결성 검증 수행 여부 (기본 true)" }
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
                    "workspace_dir": { "type": "string", "description": "공방 폴더 절대 경로 (action='roundtrip'에서 archive_path 지정 시 생략 가능)" },
                    "action": {
                        "type": "string",
                        "enum": ["diagnose", "roundtrip", "rename_variable"],
                        "description": "수행할 작업 (기본 diagnose)"
                    },
                    "archive_path": { "type": "string", "description": "roundtrip 검증할 아카이브 절대 경로 (생략 시 workspace_dir 검증)" },
                    "old_name": { "type": "string", "description": "rename_variable 기존 변수명" },
                    "new_name": { "type": "string", "description": "rename_variable 새 변수명" }
                }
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
                    "mode": {
                        "type": "string",
                        "enum": ["editdisplay", "editoutput", "editinput", "editprocess"],
                        "description": "정규식 모드 (기본 editdisplay)"
                    },
                    "user_name": { "type": "string", "description": "유저 표시 이름 (기본 User)" },
                    "variables": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "변수 오버라이드 맵"
                    },
                    "toggles": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "토글 오버라이드 맵"
                    },
                    "input_text": { "type": "string", "description": "변환 대상 원문 (생략 시 첫 메시지)" },
                    "run_lua": { "type": "boolean", "description": "샌드박스 Lua 트리거 실행 여부 (기본 true)" },
                    "lua_event": {
                        "type": "string",
                        "enum": ["start", "input", "output", "display"],
                        "description": "Lua 실행 이벤트 오버라이드"
                    }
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
                    "action": {
                        "type": "string",
                        "enum": ["list", "optimize_webp", "analyze_wizard", "apply_wizard", "import", "rename", "delete"],
                        "description": "수행할 에셋 작업"
                    },
                    "target": {
                        "type": "string",
                        "enum": ["global_note", "lorebook"],
                        "description": "apply_wizard 삽입 대상 (기본 global_note)"
                    },
                    "source_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "import할 원본 파일 절대 경로 목록"
                    },
                    "subdir": {
                        "type": "string",
                        "enum": ["icon", "background", "other"],
                        "description": "import 저장 하위 폴더 (기본 other)"
                    },
                    "convert_webp": {
                        "type": "boolean",
                        "description": "import 시 WebP 변환 여부 (기본 false)"
                    },
                    "rel_path": {
                        "type": "string",
                        "description": "rename/delete 대상 공방 상대 경로 (예: assets/other/smile.png)"
                    },
                    "new_name": {
                        "type": "string",
                        "description": "rename 새 파일명 또는 스템"
                    }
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
                    "action": {
                        "type": "string",
                        "enum": ["search", "validate"],
                        "description": "수행할 작업 (search: 태그 검색, validate: 태그 유효성 검증)"
                    },
                    "query": { "type": "string", "description": "search 검색어" },
                    "tags": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "validate 검증할 태그 목록"
                    },
                    "category": {
                        "type": "string",
                        "enum": ["general", "artist", "copyright", "character", "meta", "rating"],
                        "description": "search 카테고리 필터"
                    },
                    "limit": { "type": "integer", "description": "search 최대 반환 개수 (기본 20)" }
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
            let verify = args.get("verify").and_then(|v| v.as_bool()).unwrap_or(true);
            let summary = unpack_to_dir(src, dst).map_err(|e| e.to_string())?;
            let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
            if verify {
                if let Some(obj) = val.as_object_mut() {
                    match verify_unpacked_roundtrip(src, dst) {
                        Ok(rt) => {
                            obj.insert("roundtrip_ok".into(), Value::Bool(rt.ok));
                            obj.insert(
                                "roundtrip_drifts".into(),
                                serde_json::to_value(&rt.drifts).map_err(|e| e.to_string())?,
                            );
                        }
                        Err(err) => {
                            obj.insert("roundtrip_ok".into(), Value::Bool(false));
                            obj.insert("roundtrip_error".into(), Value::String(err.to_string()));
                        }
                    }
                }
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
                                .filter_map(|v| {
                                    v.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string())
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    if paths.is_empty() {
                        return Err(
                            "import 액션에는 최소 1개 이상의 source_paths가 필요합니다.".into(),
                        );
                    }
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
                        .ok_or_else(|| "필수 인자가 누락되었습니다: tags".to_string())?
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect();
                    serde_json::to_value(validate_tags(&tags)).map_err(|e| e.to_string())
                }
                other => Err(format!("지원하지 않는 단부루 액션입니다: {other}")),
            }
        }
        _ => Err(format!("등록되지 않은 도구입니다: {name}")),
    }
}

fn handle_jsonrpc_line(
    trimmed: &str,
    negotiated_version: &mut String,
) -> io::Result<Option<Value>> {
    let req = match serde_json::from_str::<Value>(trimmed) {
        Ok(val) => val,
        Err(err) => {
            return Ok(Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32700,
                    "message": format!("JSON 파싱 오류: {err}")
                }
            })));
        }
    };

    let Some(id_val) = req.get("id").cloned() else {
        return Ok(None);
    };
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    let response = match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(|v| v.as_str());
            let chosen = negotiate_protocol_version(requested);
            *negotiated_version = chosen.to_string();
            json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "result": {
                    "protocolVersion": chosen,
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "uifumi",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })
        }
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
                Ok(payload) => {
                    let pretty =
                        serde_json::to_string_pretty(&payload).map_err(io::Error::other)?;
                    let mut result = json!({
                        "content": [{
                            "type": "text",
                            "text": pretty
                        }]
                    });
                    if supports_structured_content(negotiated_version) {
                        if let Some(obj) = result.as_object_mut() {
                            obj.insert("structuredContent".into(), payload);
                        }
                    }
                    json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": result
                    })
                }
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

    Ok(Some(response))
}

pub fn run_stdio_server() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut negotiated_version = DEFAULT_PROTOCOL_VERSION.to_string();

    for line_res in stdin.lock().lines() {
        let line = line_res?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(response) = handle_jsonrpc_line(trimmed, &mut negotiated_version)? {
            let encoded = serde_json::to_string(&response).map_err(io::Error::other)?;
            writeln!(stdout, "{encoded}")?;
            stdout.flush()?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_json_returns_parse_error_code() {
        let mut ver = DEFAULT_PROTOCOL_VERSION.to_string();
        let resp = handle_jsonrpc_line("{broken", &mut ver).unwrap().unwrap();
        assert_eq!(resp["error"]["code"], json!(-32700));
        assert_eq!(resp["id"], Value::Null);
    }

    #[test]
    fn protocol_version_negotiation_controls_structured_content() {
        let mut ver = DEFAULT_PROTOCOL_VERSION.to_string();
        let init_old = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert_eq!(init_old["result"]["protocolVersion"], json!("2024-11-05"));
        let call_old = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"danbooru_tag","arguments":{"action":"search","query":"smile","limit":1}}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert!(call_old["result"].get("structuredContent").is_none());

        let init_new = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert_eq!(init_new["result"]["protocolVersion"], json!("2025-06-18"));
        let call_new = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"danbooru_tag","arguments":{"action":"search","query":"smile","limit":1}}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert!(call_new["result"].get("structuredContent").is_some());
    }

    #[test]
    fn tool_schemas_match_handlers_and_reject_empty_asset_import() {
        let tools = tool_definitions();
        let list = tools.as_array().unwrap();
        assert_eq!(list.len(), 6);

        let diagnose = list.iter().find(|t| t["name"] == "risu_diagnose").unwrap();
        assert!(diagnose["inputSchema"].get("required").is_none());

        let simulate = list.iter().find(|t| t["name"] == "risu_simulate").unwrap();
        assert!(simulate["inputSchema"]["properties"].get("user_name").is_some());
        assert!(simulate["inputSchema"]["properties"]["mode"].get("enum").is_some());

        let assets = list.iter().find(|t| t["name"] == "risu_assets").unwrap();
        assert!(assets["inputSchema"]["properties"]["subdir"].get("enum").is_some());

        let danbooru = list.iter().find(|t| t["name"] == "danbooru_tag").unwrap();
        assert!(danbooru["inputSchema"]["properties"]["category"].get("enum").is_some());

        let err = call_tool(
            "risu_assets",
            &json!({ "workspace_dir": ".", "action": "import", "source_paths": [] }),
        )
        .unwrap_err();
        assert!(err.contains("source_paths"));
    }
}
