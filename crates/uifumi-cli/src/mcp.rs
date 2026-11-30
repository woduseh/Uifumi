use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};
use uifumi_core::{
    assets::{
        analyze_asset_wizard, apply_asset_wizard, delete_workspace_asset,
        delete_workspace_assets_batch, import_asset_files_with_options, list_workspace_assets,
        optimize_assets_webp_with_options, rename_workspace_asset, rename_workspace_assets_batch,
    },
    danbooru::{search_tags, search_tags_batch, validate_tags},
    diagnose::{
        diagnose_workspace, diagnose_workspaces_parallel, discover_workspaces, DiagnosisReport,
    },
    diff::diff_targets,
    doctor::{
        unpack_and_verify_fast, verify_archive_roundtrip, verify_targets_roundtrip_parallel,
        verify_workspace_roundtrip,
    },
    refactor::rename_workspace_variable,
    simulate::{
        simulate_workspace, simulate_workspace_batch, SimulateCaseOverride, SimulateRequest,
        SimulateResult,
    },
    uimori::{
        list_uimori_library, pull_from_uimori, push_to_uimori, UimoriPullRequest, UimoriPushRequest,
    },
    workspace::{init_workspace, pack_from_dir, summarize, unpack_to_dir, ArtifactKind},
};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const MCP_INSTRUCTIONS: &str = "\
Uifumi는 RisuAI 아티팩트(.charx/.risum/.risup)를 평문 공방 폴더로 다룹니다.
- 자유로운 파일 편집: 공방의 마크다운·YAML·Lua·텍스트 파일은 에이전트 기본 파일 도구로 직접 읽고 수정·추가합니다.
- 자동 인식과 보존: 새 파일은 `_order.yaml`을 건드리지 않아도 로드되며(순서 지정이나 Lua 이벤트·조건 설정 시에만 편집), `.uifumi/raw.json`은 미지원 확장 필드를 자동 보존하므로 직접 수정할 필요가 없습니다.
- 6개 도메인 도구: 해체·초기화(`risu_unpack`), 제본·동기화(`risu_pack`), 진단·왕복검증·비교·변수 변경(`risu_diagnose`), 실행 시뮬레이션(`risu_simulate`), 에셋 관리(`risu_assets`), 태그 조회(`danbooru_tag`)를 목적에 맞게 사용합니다.
- 경로: 서버 작업 디렉터리와 무관하게 절대 경로를 사용합니다.";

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
    Value::Array(vec![
        json!({
            "name": "risu_unpack",
            "description": "아카이브(.charx/.risum/.risup/PNG/JSON)나 Uimori 항목을 평문 공방 폴더로 준비하거나 새 공방을 만듭니다. action: unpack(source_path, target_dir) | init(target_dir, kind?, name?) | uimori_list | uimori_pull(target_dir, target_id, resource_kind?)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["unpack", "init", "uimori_list", "uimori_pull"],
                        "description": "수행할 작업 (기본 unpack)"
                    },
                    "source_path": { "type": "string", "description": "unpack 원본 아카이브 경로" },
                    "target_dir": { "type": "string", "description": "해체·초기화·풀 결과를 저장할 공방 폴더 경로" },
                    "verify": { "type": "boolean", "description": "unpack 후 왕복 무결성 검증 여부 (기본 true)" },
                    "kind": {
                        "type": "string",
                        "enum": ["charx", "risum", "risup"],
                        "description": "init 시 생성할 아티팩트 종류 (기본 charx)"
                    },
                    "name": { "type": "string", "description": "init 시 작품 표시 이름 (기본 '새 작품')" },
                    "base_url": { "type": "string", "description": "Uimori 서버 URL (생략 시 UIMORI_URL, UIMORI_PUBLIC_ORIGIN 또는 http://127.0.0.1:4310)" },
                    "access_token": { "type": "string", "description": "Uimori 액세스 토큰 (생략 시 token_env 환경변수·레지스트리 조회)" },
                    "token_env": { "type": "string", "description": "액세스 토큰 환경변수명 (기본 UIMORI_ACCESS_TOKEN)" },
                    "resource_kind": {
                        "type": "string",
                        "enum": ["content", "prompt-preset"],
                        "description": "uimori_pull 리소스 종류 (기본 content)"
                    },
                    "target_id": { "type": "string", "description": "uimori_pull 대상 리소스 ID" }
                }
            }
        }),
        json!({
            "name": "risu_pack",
            "description": "평문 공방 폴더를 원본 규격 아카이브로 제본하거나 Uimori 서재에 반영합니다. action: pack(workspace_dir+output_path 또는 items) | uimori_push(workspace_dir 또는 workspace_dirs)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["pack", "uimori_push"],
                        "description": "수행할 작업 (기본 pack)"
                    },
                    "workspace_dir": { "type": "string", "description": "단건 공방 폴더 경로" },
                    "output_path": { "type": "string", "description": "pack 출력 아카이브 경로" },
                    "items": {
                        "type": "array",
                        "description": "배치 pack 목록 ([{ workspace_dir, output_path }])",
                        "items": {
                            "type": "object",
                            "properties": {
                                "workspace_dir": { "type": "string" },
                                "output_path": { "type": "string" }
                            },
                            "required": ["workspace_dir", "output_path"]
                        }
                    },
                    "workspace_dirs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "배치 uimori_push 대상 공방 폴더 경로 목록"
                    },
                    "base_url": { "type": "string", "description": "Uimori 서버 URL (생략 시 UIMORI_URL, UIMORI_PUBLIC_ORIGIN 또는 http://127.0.0.1:4310)" },
                    "access_token": { "type": "string", "description": "Uimori 액세스 토큰 (생략 시 token_env 환경변수·레지스트리 조회)" },
                    "token_env": { "type": "string", "description": "액세스 토큰 환경변수명 (기본 UIMORI_ACCESS_TOKEN)" },
                    "create_chat": { "type": "boolean", "description": "uimori_push 신규 등록 시 테스트 채팅방 생성 여부 (기본 false)" },
                    "force_rehash": { "type": "boolean", "description": "uimori_push 시 에셋 스탯 캐시를 무시하고 전체 SHA-256 재계산 여부 (기본 false)" }
                }
            }
        }),
        json!({
            "name": "risu_diagnose",
            "description": "공방·아카이브의 정적 오류 진단, 무손실 왕복 검증, 구조 비교, 전역 변수명 변경을 수행합니다. action: diagnose(workspace_dir|workspace_dirs|root_dir) | roundtrip(workspace_dir|archive_path|targets|root_dir) | diff(left_path, right_path) | rename_variable(workspace_dir, old_name+new_name 또는 renames)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["diagnose", "roundtrip", "diff", "rename_variable"],
                        "description": "수행할 작업 (기본 diagnose)"
                    },
                    "workspace_dir": { "type": "string", "description": "단건 공방 폴더 경로" },
                    "workspace_dirs": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "배치 진단·왕복 검증할 공방 폴더 경로 목록"
                    },
                    "root_dir": { "type": "string", "description": "하위 공방(uifumi.yaml)을 자동 탐색해 일괄 진단·왕복 검증할 루트 폴더 경로" },
                    "archive_path": { "type": "string", "description": "단건 roundtrip 검증할 아카이브 경로" },
                    "targets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "배치 roundtrip 검증할 아카이브 또는 공방 경로 목록"
                    },
                    "include_var_refs": { "type": "boolean", "description": "diagnose 결과에 전체 변수 위치 맵(var_references) 포함 여부 (기본 false, 요약 var_count만 반환)" },
                    "var_name": { "type": "string", "description": "특정 변수명의 참조 위치만 필터링 조회 (지정 시 해당 변수 var_references 자동 포함)" },
                    "only_issues": { "type": "boolean", "description": "배치 diagnose/roundtrip에서 이슈가 있는 항목만 상세 반환할지 여부 (기본 false)" },
                    "left_path": { "type": "string", "description": "diff 기준(좌측) 아카이브 또는 공방 경로" },
                    "right_path": { "type": "string", "description": "diff 비교(우측) 아카이브 또는 공방 경로" },
                    "old_name": { "type": "string", "description": "rename_variable 기존 변수명" },
                    "new_name": { "type": "string", "description": "rename_variable 새 변수명" },
                    "renames": {
                        "type": "array",
                        "description": "배치 rename_variable 목록 ([{ old_name, new_name }])",
                        "items": {
                            "type": "object",
                            "properties": {
                                "old_name": { "type": "string" },
                                "new_name": { "type": "string" }
                            },
                            "required": ["old_name", "new_name"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "risu_simulate",
            "description": "공방(.charx/.risum/.risup)의 Lua 트리거, 로어북, 1·2차 CBS, 정규식 결과와 추정 토큰 수를 단건 또는 다중 조건(cases)으로 확인합니다.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_dir": { "type": "string", "description": "공방 폴더 경로" },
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
                        "description": "기본 변수 오버라이드 맵"
                    },
                    "toggles": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "기본 토글 오버라이드 맵"
                    },
                    "input_text": { "type": "string", "description": "변환 대상 원문 (생략 시 .risup은 프롬프트 블록 전체, .charx는 첫 메시지, .risum은 background.html 자동 사용)" },
                    "prompt_id": { "type": "string", "description": ".risup 시뮬레이션 시 특정 프롬프트 블록 ID·파일명·이름만 필터링" },
                    "run_lua": { "type": "boolean", "description": "Lua 트리거 실행 여부 (기본 true)" },
                    "lua_event": {
                        "type": "string",
                        "enum": ["start", "input", "output", "display"],
                        "description": "Lua 실행 이벤트 오버라이드"
                    },
                    "include_all_stages": { "type": "boolean", "description": "변화가 없는 중간 텍스트 단계(before_text/after_lua/after_cbs)까지 모두 포함할지 여부 (기본 false)" },
                    "cases": {
                        "type": "array",
                        "description": "여러 변수·토글·입력 조건을 한 번에 비교할 케이스 오버라이드 목록",
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": { "type": "string", "description": "케이스 식별 라벨" },
                                "message": { "type": "string" },
                                "mode": {
                                    "type": "string",
                                    "enum": ["editdisplay", "editoutput", "editinput", "editprocess"]
                                },
                                "user_name": { "type": "string" },
                                "variables": { "type": "object", "additionalProperties": { "type": "string" } },
                                "toggles": { "type": "object", "additionalProperties": { "type": "string" } },
                                "input_text": { "type": "string" },
                                "prompt_id": { "type": "string" },
                                "run_lua": { "type": "boolean" },
                                "lua_event": {
                                    "type": "string",
                                    "enum": ["start", "input", "output", "display"]
                                }
                            }
                        }
                    }
                },
                "required": ["workspace_dir"]
            }
        }),
        json!({
            "name": "risu_assets",
            "description": "공방 에셋의 조회·입고·WebP 최적화·이름 변경(본문 참조 자동 갱신)·삭제와 이미지 출력 규칙 분석·반영을 수행합니다. action: list | optimize_webp | analyze_wizard | apply_wizard(target?, custom_block?) | import(source_paths, subdir?, convert_webp?) | rename(rel_path+new_name 또는 renames) | delete(rel_path 또는 rel_paths)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_dir": { "type": "string", "description": "공방 폴더 경로" },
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
                    "custom_block": {
                        "type": "string",
                        "description": "apply_wizard 시 자동 분석 블록 대신 삽입할 커스텀 마크다운 블록(선택 — `<!-- uifumi:asset-output:start -->` 마커가 없으면 자동 감쌈)"
                    },
                    "source_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "import할 원본 파일 경로 목록"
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
                    "lossless": {
                        "type": "boolean",
                        "description": "optimize_webp 또는 import(convert_webp=true) 시 무손실 WebP 사용 여부 (기본 false: 손실 q=85)"
                    },
                    "rel_path": {
                        "type": "string",
                        "description": "단건 rename/delete 대상 공방 상대 경로 (예: assets/other/smile.png)"
                    },
                    "new_name": {
                        "type": "string",
                        "description": "단건 rename 새 파일명 또는 스템"
                    },
                    "renames": {
                        "type": "array",
                        "description": "배치 rename 목록 ([{ rel_path, new_name }]) — 본문 참조도 함께 갱신",
                        "items": {
                            "type": "object",
                            "properties": {
                                "rel_path": { "type": "string" },
                                "new_name": { "type": "string" }
                            },
                            "required": ["rel_path", "new_name"]
                        }
                    },
                    "rel_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "배치 delete 대상 공방 상대 경로 목록"
                    }
                },
                "required": ["workspace_dir", "action"]
            }
        }),
        json!({
            "name": "danbooru_tag",
            "description": "오프라인 Danbooru 태그 사전에서 태그를 검색하거나 유효성 및 유사 태그를 검증합니다. action: search(query 또는 queries, category?, limit?) | validate(tags)",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["search", "validate"],
                        "description": "수행할 작업 (search: 태그 검색, validate: 태그 유효성 검증)"
                    },
                    "query": { "type": "string", "description": "단건 search 검색어" },
                    "queries": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "배치 search 검색어 목록"
                    },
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
        }),
    ])
}

fn parse_string_map(val: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(obj) = val.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            out.insert(
                k.clone(),
                v.as_str()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| v.to_string()),
            );
        }
    }
    out
}

fn parse_string_vec(val: Option<&Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_uimori_auth(args: &Value) -> (String, Option<String>) {
    let base_url =
        crate::uimori_env::resolve_uimori_url(args.get("base_url").and_then(|v| v.as_str()));
    let access_token = crate::uimori_env::resolve_uimori_token(
        args.get("access_token").and_then(|v| v.as_str()),
        args.get("token_env").and_then(|v| v.as_str()),
    );
    (base_url, access_token)
}

fn format_diagnosis_payload(
    mut report: DiagnosisReport,
    include_var_refs: bool,
    var_name_filter: Option<&str>,
) -> Result<Value, String> {
    let var_count = report.var_references.len();
    if let Some(target_var) = var_name_filter.filter(|s| !s.is_empty()) {
        report.var_references.retain(|k, _| k == target_var);
        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("var_count".into(), json!(var_count));
        }
        return Ok(val);
    }

    if include_var_refs {
        let mut val = serde_json::to_value(report).map_err(|e| e.to_string())?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("var_count".into(), json!(var_count));
        }
        Ok(val)
    } else {
        Ok(json!({
            "ok": report.ok,
            "error_count": report.error_count,
            "warning_count": report.warning_count,
            "var_count": var_count,
            "findings": report.findings
        }))
    }
}

fn format_simulate_payload(res: SimulateResult, include_all_stages: bool) -> Result<Value, String> {
    if include_all_stages {
        return serde_json::to_value(res).map_err(|e| e.to_string());
    }

    let mut obj = serde_json::Map::new();
    obj.insert(
        "active_lore".into(),
        serde_json::to_value(&res.active_lore).map_err(|e| e.to_string())?,
    );
    if !res.prompt_blocks.is_empty() {
        obj.insert(
            "prompt_blocks".into(),
            serde_json::to_value(&res.prompt_blocks).map_err(|e| e.to_string())?,
        );
    }
    if res.after_lua != res.before_text {
        obj.insert("before_text".into(), Value::String(res.before_text.clone()));
        obj.insert("after_lua".into(), Value::String(res.after_lua.clone()));
    }
    if res.after_cbs != res.after_regex {
        obj.insert("after_cbs".into(), Value::String(res.after_cbs));
    }
    obj.insert("after_regex".into(), Value::String(res.after_regex));
    if !res.applied_regex.is_empty() {
        obj.insert(
            "applied_regex".into(),
            serde_json::to_value(res.applied_regex).map_err(|e| e.to_string())?,
        );
    }
    if !res.lua_logs.is_empty() {
        obj.insert(
            "lua_logs".into(),
            serde_json::to_value(res.lua_logs).map_err(|e| e.to_string())?,
        );
    }
    if let Some(err) = res.lua_error {
        obj.insert("lua_error".into(), Value::String(err));
    }
    if !res.trigger_traces.is_empty() {
        obj.insert(
            "trigger_traces".into(),
            serde_json::to_value(res.trigger_traces).map_err(|e| e.to_string())?,
        );
    }
    if !res.resolved_variables.is_empty() {
        obj.insert(
            "resolved_variables".into(),
            serde_json::to_value(res.resolved_variables).map_err(|e| e.to_string())?,
        );
    }
    obj.insert("estimated_tokens".into(), json!(res.estimated_tokens));
    Ok(Value::Object(obj))
}

fn collect_batch_workspaces(args: &Value) -> Result<Option<Vec<PathBuf>>, String> {
    let explicit_dirs = parse_string_vec(args.get("workspace_dirs"));
    let root_dir = args
        .get("root_dir")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if explicit_dirs.is_empty() && root_dir.is_none() {
        return Ok(None);
    }

    let mut out: Vec<PathBuf> = Vec::new();
    for raw in explicit_dirs {
        let p = PathBuf::from(raw);
        if p.join("uifumi.yaml").is_file() {
            out.push(p);
        } else {
            let discovered = discover_workspaces(&p).map_err(|e| e.to_string())?;
            if discovered.is_empty() {
                out.push(p);
            } else {
                out.extend(discovered);
            }
        }
    }
    if let Some(root) = root_dir {
        let discovered = discover_workspaces(Path::new(root)).map_err(|e| e.to_string())?;
        out.extend(discovered);
    }
    out.sort();
    out.dedup();
    if out.is_empty() {
        return Err("지정한 경로에서 uifumi.yaml 공방을 찾지 못했습니다.".into());
    }
    Ok(Some(out))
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
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("unpack");
            match action {
                "unpack" => {
                    let src = Path::new(str_arg("source_path")?);
                    let dst = Path::new(str_arg("target_dir")?);
                    let verify = args.get("verify").and_then(|v| v.as_bool()).unwrap_or(true);
                    if verify {
                        let (summary, _doc, rt) =
                            unpack_and_verify_fast(src, dst).map_err(|e| e.to_string())?;
                        let mut val = serde_json::to_value(summary).map_err(|e| e.to_string())?;
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("roundtrip_ok".into(), Value::Bool(rt.ok));
                            obj.insert(
                                "roundtrip_drifts".into(),
                                serde_json::to_value(&rt.drifts).map_err(|e| e.to_string())?,
                            );
                        }
                        Ok(val)
                    } else {
                        let summary = unpack_to_dir(src, dst).map_err(|e| e.to_string())?;
                        serde_json::to_value(summary).map_err(|e| e.to_string())
                    }
                }
                "init" => {
                    let dst_str = args
                        .get("target_dir")
                        .or_else(|| args.get("workspace_dir"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "필수 인자가 누락되었습니다: target_dir".to_string())?;
                    let kind = match args.get("kind").and_then(|v| v.as_str()).unwrap_or("charx") {
                        "charx" => ArtifactKind::Charx,
                        "risum" => ArtifactKind::Risum,
                        "risup" => ArtifactKind::Risup,
                        other => return Err(format!("지원하지 않는 아티팩트 종류입니다: {other}")),
                    };
                    let work_name = args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("새 작품");
                    let doc =
                        init_workspace(Path::new(dst_str), kind, work_name).map_err(|e| e.to_string())?;
                    serde_json::to_value(summarize(&doc)).map_err(|e| e.to_string())
                }
                "uimori_list" => {
                    let (base_url, token) = resolve_uimori_auth(args);
                    let items = list_uimori_library(&base_url, token.as_deref())
                        .map_err(|e| e.to_string())?;
                    Ok(json!({
                        "base_url": base_url,
                        "count": items.len(),
                        "items": items
                    }))
                }
                "uimori_pull" => {
                    let dst_str = args
                        .get("target_dir")
                        .or_else(|| args.get("workspace_dir"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| "필수 인자가 누락되었습니다: target_dir".to_string())?;
                    let target_id = str_arg("target_id")?.to_string();
                    let resource_kind = args
                        .get("resource_kind")
                        .and_then(|v| v.as_str())
                        .unwrap_or("content")
                        .to_string();
                    let (base_url, access_token) = resolve_uimori_auth(args);
                    let res = pull_from_uimori(
                        &UimoriPullRequest {
                            base_url,
                            access_token,
                            resource_kind,
                            target_id,
                        },
                        Path::new(dst_str),
                    )
                    .map_err(|e| e.to_string())?;
                    serde_json::to_value(res).map_err(|e| e.to_string())
                }
                other => Err(format!("지원하지 않는 risu_unpack 액션입니다: {other}")),
            }
        }
        "risu_pack" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("pack");
            match action {
                "pack" => {
                    if let Some(items_arr) = args.get("items").and_then(|v| v.as_array()) {
                        if items_arr.is_empty() {
                            return Err("items 배열이 비어 있습니다.".into());
                        }
                        let mut pairs = Vec::with_capacity(items_arr.len());
                        for item in items_arr {
                            let ws = item
                                .get("workspace_dir")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "items 항목에 workspace_dir이 누락되었습니다.".to_string())?;
                            let out = item
                                .get("output_path")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "items 항목에 output_path가 누락되었습니다.".to_string())?;
                            pairs.push((PathBuf::from(ws), PathBuf::from(out)));
                        }
                        let mut packed = Vec::with_capacity(pairs.len());
                        for (ws, dst) in pairs {
                            let rep = pack_from_dir(&ws, &dst).map_err(|e| e.to_string())?;
                            packed.push(rep);
                        }
                        Ok(json!({
                            "count": packed.len(),
                            "items": packed
                        }))
                    } else {
                        let ws = Path::new(str_arg("workspace_dir")?);
                        let dst = Path::new(str_arg("output_path")?);
                        let out = pack_from_dir(ws, dst).map_err(|e| e.to_string())?;
                        serde_json::to_value(out).map_err(|e| e.to_string())
                    }
                }
                "uimori_push" => {
                    let (base_url, access_token) = resolve_uimori_auth(args);
                    let create_chat = args
                        .get("create_chat")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let force_rehash = args
                        .get("force_rehash")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let req = UimoriPushRequest {
                        base_url,
                        access_token,
                        create_chat,
                        force_rehash,
                    };
                    let batch_dirs = parse_string_vec(args.get("workspace_dirs"));
                    if !batch_dirs.is_empty() {
                        let mut pushed = Vec::with_capacity(batch_dirs.len());
                        for dir_str in batch_dirs {
                            let res =
                                push_to_uimori(Path::new(&dir_str), &req).map_err(|e| e.to_string())?;
                            pushed.push(res);
                        }
                        Ok(json!({
                            "count": pushed.len(),
                            "items": pushed
                        }))
                    } else {
                        let ws = Path::new(str_arg("workspace_dir")?);
                        let out = push_to_uimori(ws, &req).map_err(|e| e.to_string())?;
                        serde_json::to_value(out).map_err(|e| e.to_string())
                    }
                }
                other => Err(format!("지원하지 않는 risu_pack 액션입니다: {other}")),
            }
        }
        "risu_diagnose" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("diagnose");
            match action {
                "diagnose" => {
                    let include_var_refs = args
                        .get("include_var_refs")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let var_name_filter = args.get("var_name").and_then(|v| v.as_str());
                    let only_issues = args
                        .get("only_issues")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);

                    if let Some(dirs) = collect_batch_workspaces(args)? {
                        let results = diagnose_workspaces_parallel(&dirs);
                        let mut all_ok = true;
                        let mut total_errors = 0usize;
                        let mut total_warnings = 0usize;
                        let mut items = Vec::new();

                        for (dir, res) in results {
                            match res {
                                Ok(rep) => {
                                    if !rep.ok {
                                        all_ok = false;
                                    }
                                    total_errors += rep.error_count;
                                    total_warnings += rep.warning_count;
                                    let has_issue =
                                        rep.error_count > 0 || rep.warning_count > 0 || !rep.ok;
                                    if !only_issues || has_issue || var_name_filter.is_some() {
                                        let mut entry = format_diagnosis_payload(
                                            rep,
                                            include_var_refs,
                                            var_name_filter,
                                        )?;
                                        if let Some(obj) = entry.as_object_mut() {
                                            obj.insert(
                                                "workspace_dir".into(),
                                                Value::String(dir.display().to_string()),
                                            );
                                        }
                                        items.push(entry);
                                    }
                                }
                                Err(err) => {
                                    all_ok = false;
                                    total_errors += 1;
                                    items.push(json!({
                                        "workspace_dir": dir.display().to_string(),
                                        "ok": false,
                                        "error": err.to_string()
                                    }));
                                }
                            }
                        }

                        Ok(json!({
                            "ok": all_ok,
                            "total_workspaces": dirs.len(),
                            "total_errors": total_errors,
                            "total_warnings": total_warnings,
                            "items": items
                        }))
                    } else {
                        let ws = Path::new(str_arg("workspace_dir")?);
                        let out = diagnose_workspace(ws).map_err(|e| e.to_string())?;
                        format_diagnosis_payload(out, include_var_refs, var_name_filter)
                    }
                }
                "roundtrip" => {
                    let only_issues = args
                        .get("only_issues")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let raw_targets = parse_string_vec(args.get("targets"));
                    let batch_targets: Option<Vec<PathBuf>> = if !raw_targets.is_empty() {
                        Some(raw_targets.into_iter().map(PathBuf::from).collect())
                    } else {
                        collect_batch_workspaces(args)?
                    };

                    if let Some(targets) = batch_targets {
                        let results = verify_targets_roundtrip_parallel(&targets);
                        let mut all_ok = true;
                        let mut passed = 0usize;
                        let mut items = Vec::new();

                        for (target, res) in results {
                            match res {
                                Ok(rep) => {
                                    if rep.ok {
                                        passed += 1;
                                    } else {
                                        all_ok = false;
                                    }
                                    if !only_issues || !rep.ok {
                                        items.push(
                                            serde_json::to_value(rep).map_err(|e| e.to_string())?,
                                        );
                                    }
                                }
                                Err(err) => {
                                    all_ok = false;
                                    items.push(json!({
                                        "ok": false,
                                        "source_label": target.display().to_string(),
                                        "error": err.to_string()
                                    }));
                                }
                            }
                        }

                        Ok(json!({
                            "ok": all_ok,
                            "total_targets": targets.len(),
                            "passed": passed,
                            "items": items
                        }))
                    } else {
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
                }
                "diff" => {
                    let left = Path::new(str_arg("left_path")?);
                    let right = Path::new(str_arg("right_path")?);
                    let report = diff_targets(left, right).map_err(|e| e.to_string())?;
                    serde_json::to_value(report).map_err(|e| e.to_string())
                }
                "rename_variable" => {
                    let ws = Path::new(str_arg("workspace_dir")?);
                    if let Some(arr) = args.get("renames").and_then(|v| v.as_array()) {
                        if arr.is_empty() {
                            return Err("renames 배열이 비어 있습니다.".into());
                        }
                        let mut reports = Vec::with_capacity(arr.len());
                        for item in arr {
                            let old_n = item
                                .get("old_name")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "renames 항목에 old_name이 누락되었습니다.".to_string())?;
                            let new_n = item
                                .get("new_name")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "renames 항목에 new_name이 누락되었습니다.".to_string())?;
                            reports.push(
                                rename_workspace_variable(ws, old_n, new_n)
                                    .map_err(|e| e.to_string())?,
                            );
                        }
                        Ok(json!({ "count": reports.len(), "items": reports }))
                    } else {
                        let old_name = str_arg("old_name")?;
                        let new_name = str_arg("new_name")?;
                        let report = rename_workspace_variable(ws, old_name, new_name)
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(report).map_err(|e| e.to_string())
                    }
                }
                other => Err(format!("지원하지 않는 진단 액션입니다: {other}")),
            }
        }
        "risu_simulate" => {
            let ws = Path::new(str_arg("workspace_dir")?);
            let include_all_stages = args
                .get("include_all_stages")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let base_req = SimulateRequest {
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
                variables: parse_string_map(args.get("variables")),
                toggles: parse_string_map(args.get("toggles")),
                input_text: args
                    .get("input_text")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                prompt_id: args
                    .get("prompt_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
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

            if let Some(cases_arr) = args.get("cases").and_then(|v| v.as_array()) {
                if cases_arr.is_empty() {
                    return Err("cases 배열이 비어 있습니다.".into());
                }
                let mut parsed_cases = Vec::with_capacity(cases_arr.len());
                for c in cases_arr {
                    parsed_cases.push(SimulateCaseOverride {
                        label: c
                            .get("label")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        message: c.get("message").and_then(|v| v.as_str()).map(String::from),
                        mode: c.get("mode").and_then(|v| v.as_str()).map(String::from),
                        user_name: c.get("user_name").and_then(|v| v.as_str()).map(String::from),
                        variables: parse_string_map(c.get("variables")),
                        toggles: parse_string_map(c.get("toggles")),
                        input_text: c.get("input_text").and_then(|v| v.as_str()).map(String::from),
                        prompt_id: c
                            .get("prompt_id")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(String::from),
                        run_lua: c.get("run_lua").and_then(|v| v.as_bool()),
                        lua_event: c.get("lua_event").and_then(|v| v.as_str()).map(String::from),
                    });
                }
                let batch = simulate_workspace_batch(ws, &base_req, &parsed_cases)
                    .map_err(|e| e.to_string())?;
                let mut out_cases = Vec::with_capacity(batch.len());
                for (label, sim_res) in batch {
                    let mut entry = format_simulate_payload(sim_res, include_all_stages)?;
                    if let Some(obj) = entry.as_object_mut() {
                        obj.insert("label".into(), Value::String(label));
                    }
                    out_cases.push(entry);
                }
                Ok(json!({
                    "case_count": out_cases.len(),
                    "cases": out_cases
                }))
            } else {
                let out = simulate_workspace(ws, &base_req).map_err(|e| e.to_string())?;
                format_simulate_payload(out, include_all_stages)
            }
        }
        "risu_assets" => {
            let ws = Path::new(str_arg("workspace_dir")?);
            let action = str_arg("action")?;
            match action {
                "list" => serde_json::to_value(
                    list_workspace_assets(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "optimize_webp" => {
                    let lossless = args
                        .get("lossless")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    serde_json::to_value(
                        optimize_assets_webp_with_options(ws, lossless)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())
                }
                "analyze_wizard" => serde_json::to_value(
                    analyze_asset_wizard(ws).map_err(|e| e.to_string())?,
                )
                .map_err(|e| e.to_string()),
                "apply_wizard" => {
                    let target = args
                        .get("target")
                        .and_then(|v| v.as_str())
                        .unwrap_or("global_note");
                    let custom_block = args.get("custom_block").and_then(|v| v.as_str());
                    let block = apply_asset_wizard(ws, target, custom_block)
                        .map_err(|e| e.to_string())?;
                    Ok(json!({ "applied": true, "target": target, "block": block }))
                }
                "import" => {
                    let paths = parse_string_vec(args.get("source_paths"));
                    if paths.is_empty() {
                        return Err(
                            "import 액션에는 최소 1개 이상의 source_paths가 필요합니다.".into(),
                        );
                    }
                    let convert = args
                        .get("convert_webp")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let lossless = args
                        .get("lossless")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let subdir = args
                        .get("subdir")
                        .and_then(|v| v.as_str())
                        .unwrap_or("other");
                    serde_json::to_value(
                        import_asset_files_with_options(ws, &paths, subdir, convert, lossless)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())
                }
                "rename" => {
                    if let Some(arr) = args.get("renames").and_then(|v| v.as_array()) {
                        if arr.is_empty() {
                            return Err("renames 배열이 비어 있습니다.".into());
                        }
                        let mut pairs = Vec::with_capacity(arr.len());
                        for item in arr {
                            let rel = item
                                .get("rel_path")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "renames 항목에 rel_path가 누락되었습니다.".to_string())?;
                            let new_n = item
                                .get("new_name")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                                .ok_or_else(|| "renames 항목에 new_name이 누락되었습니다.".to_string())?;
                            pairs.push((rel.to_string(), new_n.to_string()));
                        }
                        let report = rename_workspace_assets_batch(ws, &pairs)
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(report).map_err(|e| e.to_string())
                    } else {
                        let rel = str_arg("rel_path")?;
                        let new_name = str_arg("new_name")?;
                        let report = rename_workspace_asset(ws, rel, new_name)
                            .map_err(|e| e.to_string())?;
                        serde_json::to_value(report).map_err(|e| e.to_string())
                    }
                }
                "delete" => {
                    let rel_paths = parse_string_vec(args.get("rel_paths"));
                    if !rel_paths.is_empty() {
                        let deleted = delete_workspace_assets_batch(ws, &rel_paths)
                            .map_err(|e| e.to_string())?;
                        Ok(json!({ "deleted": true, "count": deleted.len(), "paths": deleted }))
                    } else {
                        let rel = str_arg("rel_path")?;
                        delete_workspace_asset(ws, rel).map_err(|e| e.to_string())?;
                        Ok(json!({ "deleted": true, "path": rel }))
                    }
                }
                other => Err(format!("지원하지 않는 에셋 액션입니다: {other}")),
            }
        }
        "danbooru_tag" => {
            let action = str_arg("action")?;
            match action {
                "search" => {
                    let category = args.get("category").and_then(|v| v.as_str());
                    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
                    let queries = parse_string_vec(args.get("queries"));
                    if !queries.is_empty() {
                        let batch = search_tags_batch(&queries, category, limit);
                        Ok(json!({ "results": batch }))
                    } else {
                        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                        serde_json::to_value(search_tags(query, category, limit))
                            .map_err(|e| e.to_string())
                    }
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
                    },
                    "instructions": MCP_INSTRUCTIONS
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
                    let compact = serde_json::to_string(&payload).map_err(io::Error::other)?;
                    let mut result = json!({
                        "content": [{
                            "type": "text",
                            "text": compact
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
    use std::fs;

    #[test]
    fn invalid_json_returns_parse_error_code() {
        let mut ver = DEFAULT_PROTOCOL_VERSION.to_string();
        let resp = handle_jsonrpc_line("{broken", &mut ver).unwrap().unwrap();
        assert_eq!(resp["error"]["code"], json!(-32700));
        assert_eq!(resp["id"], Value::Null);
    }

    #[test]
    fn protocol_version_negotiation_controls_structured_content_and_uses_compact_text() {
        let mut ver = DEFAULT_PROTOCOL_VERSION.to_string();
        let init_old = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert_eq!(init_old["result"]["protocolVersion"], json!("2024-11-05"));
        assert!(init_old["result"]["instructions"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty()));
        let call_old = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"danbooru_tag","arguments":{"action":"search","query":"smile","limit":1}}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert!(call_old["result"].get("structuredContent").is_none());
        let compact_text = call_old["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!compact_text.contains('\n'));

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
    fn tool_schemas_stay_six_tools_and_support_batch_workflows() {
        let tools = tool_definitions();
        let list = tools.as_array().unwrap();
        assert_eq!(list.len(), 6);

        let err = call_tool(
            "risu_assets",
            &json!({ "workspace_dir": ".", "action": "import", "source_paths": [] }),
        )
        .unwrap_err();
        assert!(err.contains("source_paths"));

        let root = std::env::temp_dir().join(format!("uifumi_mcp_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let ws_a = root.join("bot-a");
        let ws_b = root.join("preset-b");

        call_tool(
            "risu_unpack",
            &json!({
                "action": "init",
                "target_dir": ws_a.to_string_lossy(),
                "kind": "charx",
                "name": "BotA"
            }),
        )
        .unwrap();
        call_tool(
            "risu_unpack",
            &json!({
                "action": "init",
                "target_dir": ws_b.to_string_lossy(),
                "kind": "risup",
                "name": "PresetB"
            }),
        )
        .unwrap();

        fs::write(ws_a.join("variables.txt"), "hp=100\n").unwrap();
        fs::write(ws_a.join("first-message.md"), "HP={{getvar::hp}}").unwrap();

        let single_diag = call_tool(
            "risu_diagnose",
            &json!({ "workspace_dir": ws_a.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(single_diag["ok"], true);
        assert_eq!(single_diag["var_count"], 1);
        assert!(single_diag.get("var_references").is_none());

        let batch_diag = call_tool(
            "risu_diagnose",
            &json!({ "root_dir": root.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(batch_diag["ok"], true);
        assert_eq!(batch_diag["total_workspaces"], 2);

        let batch_rt = call_tool(
            "risu_diagnose",
            &json!({ "action": "roundtrip", "root_dir": root.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(batch_rt["ok"], true);
        assert_eq!(batch_rt["passed"], 2);

        let wiz_out = call_tool(
            "risu_assets",
            &json!({
                "workspace_dir": ws_a.to_string_lossy(),
                "action": "apply_wizard",
                "target": "lorebook",
                "custom_block": "[Image Output Rules]\n- Use `<img src=\"hero_smile\">`"
            }),
        )
        .unwrap();
        assert_eq!(wiz_out["applied"], true);
        let wiz_block = wiz_out["block"].as_str().unwrap();
        assert!(wiz_block.starts_with("<!-- uifumi:asset-output:start -->"));
        assert!(wiz_block.ends_with("<!-- uifumi:asset-output:end -->"));

        let _ = fs::remove_dir_all(&root);

        let batch_tags = call_tool(
            "danbooru_tag",
            &json!({ "action": "search", "queries": ["long_hair", "smile"], "limit": 2 }),
        )
        .unwrap();
        assert_eq!(batch_tags["results"]["long_hair"][0]["name"], "long_hair");
        assert_eq!(batch_tags["results"]["smile"][0]["name"], "smile");
    }
}
