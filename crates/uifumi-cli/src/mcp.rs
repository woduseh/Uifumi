use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    panic::{catch_unwind, AssertUnwindSafe},
};
use uifumi_core::ops::{
    execute_assets_op_with_media, execute_danbooru_op, execute_diagnose_op_with_auth,
    execute_pack_op, execute_refactor_op, execute_simulate_op, execute_unpack_op, AssetsOpRequest,
    DanbooruOpRequest, DiagnoseOpRequest, OpCallOutput, PackOpRequest, RefactorOpRequest,
    SimulateOpRequest, UnpackOpRequest,
};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_MCP_LINE_BYTES: usize = 64 * 1024 * 1024;
const MCP_INSTRUCTIONS: &str = "\
Uifumi는 RisuAI 아티팩트(.charx/.risum/.risup)를 평문 공방 폴더로 다룹니다.
- 자유로운 파일 편집: 공방의 마크다운·YAML·Lua·텍스트 파일은 에이전트 기본 파일 도구로 직접 읽고 수정·추가합니다.
- 자동 인식과 보존: 새 파일은 `_order.yaml`을 건드리지 않아도 로드되며(순서 지정이나 Lua 이벤트·조건 설정 시에만 편집), `.uifumi/raw.json`은 미지원 확장 필드를 자동 보존하므로 직접 수정할 필요가 없습니다.
- 7개 도메인 도구: 해체·초기화·풀(`risu_unpack`), 제본·푸시(`risu_pack`), 읽기 전용 탐색·진단·왕복검증·감사·비교(`risu_diagnose`), 전역 변수 리팩터링(`risu_refactor`), 시뮬레이션·정규식·시나리오 테스트(`risu_simulate`), 에셋 조회·프리뷰(썸네일/원본·배치)·입고(경로/base64)·최적화·변경(`risu_assets`), 태그 조회(`danbooru_tag`)를 목적에 맞게 사용합니다.
- Uimori v0.63+ 연동: `risu_unpack(action=\"uimori_pull\")`과 `risu_diagnose(action=\"audit\")`는 `resource_kind` 생략 시 콘텐츠→프리셋을 자동 판별합니다. `risu_pack(action=\"uimori_push\")`는 `expected_revision`을 생략하면 서재의 최신 메타데이터를 유지한 채 마찰 없이 즉시 인플레이스 반영하며(`target_id`/`uimori_id`로 미연결 공방 직접 연결 가능), 명시한 경우에만 리비전 충돌을 검사합니다. 네이티브 작품(`native-work-v1`)과 네이티브 창작 프리셋(`native-semantic`)은 Uimori MCP(`resource_read` / `resource_patch` / `resource_save`)로 편집합니다.
- 시뮬레이션: `risu_simulate`는 `edittrans` 정규식 모드와 `llm_mock`(Lua `LLM`/`axLLM`/`simpleLLM` 오프라인 모의 응답)을 지원합니다.
- 권장 워크플로: 낯선 공방은 `risu_diagnose(action=\"inspect\")`로 구조를 1회에 파악하고, 필요 시 `dry_run: true`로 변경·푸시 영향을 미리 확인할 수 있습니다.
- 경로: 서버 작업 디렉터리와 무관하게 절대 경로를 사용합니다.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpTool {
    RisuUnpack,
    RisuPack,
    RisuDiagnose,
    RisuRefactor,
    RisuSimulate,
    RisuAssets,
    DanbooruTag,
}

impl McpTool {
    const ALL: [Self; 7] = [
        Self::RisuUnpack,
        Self::RisuPack,
        Self::RisuDiagnose,
        Self::RisuRefactor,
        Self::RisuSimulate,
        Self::RisuAssets,
        Self::DanbooruTag,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::RisuUnpack => "risu_unpack",
            Self::RisuPack => "risu_pack",
            Self::RisuDiagnose => "risu_diagnose",
            Self::RisuRefactor => "risu_refactor",
            Self::RisuSimulate => "risu_simulate",
            Self::RisuAssets => "risu_assets",
            Self::DanbooruTag => "danbooru_tag",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    fn definition(self) -> Value {
        match self {
            Self::RisuUnpack => risu_unpack_tool(),
            Self::RisuPack => risu_pack_tool(),
            Self::RisuDiagnose => risu_diagnose_tool(),
            Self::RisuRefactor => risu_refactor_tool(),
            Self::RisuSimulate => risu_simulate_tool(),
            Self::RisuAssets => risu_assets_tool(),
            Self::DanbooruTag => danbooru_tag_tool(),
        }
    }

    fn call(self, args: &Value) -> Result<OpCallOutput, String> {
        let name = self.name();
        let parse_err = |e: serde_json::Error| format!("도구 인자 파싱 오류({name}): {e}");
        match self {
            Self::RisuUnpack => {
                let req: UnpackOpRequest = serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_unpack_op(req, resolve_uimori_auth).map(OpCallOutput::json)
            }
            Self::RisuPack => {
                let req: PackOpRequest = serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_pack_op(req, resolve_uimori_auth).map(OpCallOutput::json)
            }
            Self::RisuDiagnose => {
                let req: DiagnoseOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_diagnose_op_with_auth(req, resolve_uimori_auth).map(OpCallOutput::json)
            }
            Self::RisuRefactor => {
                let req: RefactorOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_refactor_op(req).map(OpCallOutput::json)
            }
            Self::RisuSimulate => {
                let req: SimulateOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_simulate_op(req).map(OpCallOutput::json)
            }
            Self::RisuAssets => {
                let req: AssetsOpRequest = serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_assets_op_with_media(req)
            }
            Self::DanbooruTag => {
                let req: DanbooruOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_danbooru_op(req).map(OpCallOutput::json)
            }
        }
    }
}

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

fn lua_event_schema(description: Option<&str>) -> Value {
    let mut obj = json!({
        "type": "string",
        "enum": [
            "start",
            "input",
            "output",
            "display",
            "request",
            "button",
            "form",
            "manual",
            "editdisplay",
            "editinput",
            "editoutput",
            "editprocess",
            "editrequest"
        ]
    });
    if let (Some(desc), Some(map)) = (description, obj.as_object_mut()) {
        map.insert("description".into(), Value::String(desc.to_string()));
    }
    obj
}

fn risu_simulate_tool() -> Value {
    let chat_history_schema = json!({
        "type": "array",
        "description": "멀티턴 대화 이력([{ role, content }])",
        "items": {
            "type": "object",
            "properties": {
                "role": { "type": "string" },
                "content": { "type": "string" }
            },
            "required": ["role", "content"]
        }
    });
    let string_map_schema = json!({
        "type": "object",
        "additionalProperties": { "type": "string" }
    });
    let mode_schema = json!({
        "type": "string",
        "enum": ["editdisplay", "editoutput", "editinput", "editprocess", "edittrans"]
    });
    let cases_schema = json!({
        "type": "array",
        "description": "여러 변수·토글·입력 조건을 한 번에 비교할 케이스 오버라이드 목록",
        "items": {
            "type": "object",
            "properties": {
                "label": { "type": "string", "description": "케이스 식별 라벨" },
                "message": { "type": "string" },
                "mode": mode_schema,
                "user_name": { "type": "string" },
                "variables": string_map_schema,
                "toggles": string_map_schema,
                "input_text": { "type": "string" },
                "prompt_id": { "type": "string" },
                "run_lua": { "type": "boolean" },
                "lua_event": lua_event_schema(None),
                "chat_history": chat_history_schema,
                "persona_prompt": { "type": "string" },
                "author_note": { "type": "string" },
                "scan_depth": { "type": "integer" },
                "enable_recursion": { "type": "boolean" },
                "seed": { "type": "integer" },
                "llm_mock": { "type": "string", "description": "Lua LLM/axLLM/simpleLLM 호출 모의 응답 문자열" }
            }
        }
    });
    let string_array_schema = json!({ "type": "array", "items": { "type": "string" } });
    let turn_expect_schema = json!({
        "type": "object",
        "properties": {
            "vars": string_map_schema,
            "output_contains": string_array_schema,
            "output_not_contains": string_array_schema,
            "prompt_contains": string_array_schema,
            "prompt_not_contains": string_array_schema,
            "active_lore_contains": string_array_schema,
            "active_lore_not_contains": string_array_schema,
            "applied_regex_contains": string_array_schema,
            "no_unexpanded_cbs": { "type": "boolean" },
            "no_lua_error": { "type": "boolean" },
            "max_tokens": { "type": "integer" }
        }
    });
    let test_turn_schema = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "user": { "type": "string" },
            "assistant_reply": { "type": "string" },
            "input_text": { "type": "string" },
            "mode": mode_schema,
            "lua_event": lua_event_schema(None),
            "variables": string_map_schema,
            "toggles": string_map_schema,
            "llm_mock": { "type": "string" },
            "expect": turn_expect_schema
        }
    });
    let scenarios_schema = json!({
        "type": "array",
        "description": "action=test 시 파일 대신 직접 전달할 인라인 멀티턴 시나리오 목록",
        "items": {
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "user_name": { "type": "string" },
                "mode": mode_schema,
                "persona_prompt": { "type": "string" },
                "author_note": { "type": "string" },
                "scan_depth": { "type": "integer" },
                "enable_recursion": { "type": "boolean" },
                "seed": { "type": "integer" },
                "llm_mock": { "type": "string" },
                "run_lua": { "type": "boolean" },
                "variables": string_map_schema,
                "toggles": string_map_schema,
                "chat_history": chat_history_schema,
                "turns": {
                    "type": "array",
                    "items": test_turn_schema
                }
            }
        }
    });
    let regex_rule_schema = json!({
        "type": "object",
        "description": "action=regex 시 인라인으로 테스트할 정규식 규칙",
        "properties": {
            "comment": { "type": "string" },
            "type": mode_schema,
            "flag": { "type": "string", "description": "정규식 플래그 (예: g, gi, gms)" },
            "able_flag": { "type": "boolean" },
            "in": { "type": "string", "description": "정규식 검색 패턴" },
            "out": { "type": "string", "description": "치환 문자열(CBS 지원)" }
        },
        "required": ["in"]
    });
    json!({
        "name": McpTool::RisuSimulate.name(),
        "description": "공방(.charx/.risum/.risup)의 Lua 트리거, 멀티턴 로어북(스캔 깊이·확률·재귀), 역할별 프롬프트 조립, 1·2차 CBS, 정규식 결과를 단건/배치(cases)로 확인하거나 단일 정규식(regex) 및 선언형 멀티턴 시나리오 테스트(test)를 실행합니다. action: run(기본) | regex | test",
        "annotations": {
            "title": "Simulate & Test Workspace",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["run", "regex", "test"],
                    "description": "수행할 작업 (기본 run: 전체 시뮬레이션, regex: 단일 정규식 규칙 테스트, test: 멀티턴 시나리오 테스트)"
                },
                "workspace_dir": { "type": "string", "description": "공방 폴더 경로" },
                "message": { "type": "string", "description": "유저 입력 메시지" },
                "mode": {
                    "type": "string",
                    "enum": ["editdisplay", "editoutput", "editinput", "editprocess", "edittrans"],
                    "description": "정규식 모드 (기본 editdisplay; 번역 후처리 edittrans 지원)"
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
                "lua_event": lua_event_schema(Some("Lua 실행 이벤트 오버라이드")),
                "chat_history": chat_history_schema,
                "persona_prompt": { "type": "string", "description": "유저 페르소나 프롬프트({{persona}}·프롬프트 컴파일용)" },
                "author_note": { "type": "string", "description": "작가 노트 프롬프트" },
                "scan_depth": { "type": "integer", "description": "로어북 키워드 스캔 대화 깊이 (기본 10)" },
                "enable_recursion": { "type": "boolean", "description": "로어북 재귀 스캔 활성화 여부 (기본 false)" },
                "seed": { "type": "integer", "description": "결정적 난수·주사위·로어북 확률용 시드 (명시하면 시각을 2000-01-01 UTC로 고정)" },
                "llm_mock": { "type": "string", "description": "Lua LLM/axLLM/simpleLLM 호출 시 반환할 오프라인 모의 응답 문자열 (생략 시 빈 문자열)" },
                "include_all_stages": { "type": "boolean", "description": "변화가 없는 중간 텍스트 단계(before_text/after_lua/after_cbs)까지 모두 포함할지 여부 (기본 false)" },
                "suite_path": { "type": "string", "description": "action=test 시 특정 스위트 YAML 파일 또는 폴더 경로 (생략 시 .uifumi/tests/*.yaml 자동 탐색)" },
                "scenarios": scenarios_schema,
                "only_failures": { "type": "boolean", "description": "action=test 시 실패한 시나리오·턴만 반환할지 여부 (기본 false)" },
                "rule": regex_rule_schema,
                "regex_file": { "type": "string", "description": "action=regex 시 공방 내 기존 정규식 파일 경로(예: scripts/regex/rule.yaml) 또는 이름/ID" },
                "sample_text": { "type": "string", "description": "action=regex 시 정규식을 적용해 볼 샘플 텍스트" },
                "cases": cases_schema
            },
            "required": ["workspace_dir"]
        }
    })
}

fn risu_diagnose_tool() -> Value {
    json!({
        "name": McpTool::RisuDiagnose.name(),
        "description": "공방·아카이브의 읽기 전용 구조 요약(inspect), 정적 오류 진단(diagnose), 무손실 왕복 검증(roundtrip), 원샷 통합 감사(audit), 구조 비교(diff)를 수행합니다. 변수명 변경은 risu_refactor를 사용하세요.",
        "annotations": {
            "title": "Diagnose & Inspect Workspace",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["inspect", "diagnose", "roundtrip", "audit", "diff"],
                    "description": "수행할 읽기 전용 작업 (기본 diagnose; inspect: 1회 호출로 공방 매니페스트·목차·링크·테스트 현황 요약)"
                },
                "workspace_dir": { "type": "string", "description": "단건 공방 폴더 경로" },
                "workspace_dirs": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "배치 탐색·진단·왕복 검증·감사할 공방 폴더 경로 목록"
                },
                "root_dir": { "type": "string", "description": "하위 공방(uifumi.yaml)을 자동 탐색해 일괄 처리할 루트 폴더 경로" },
                "archive_path": { "type": "string", "description": "단건 roundtrip 검증할 아카이브 경로" },
                "targets": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "배치 roundtrip/audit 대상 아카이브 또는 공방 경로 목록"
                },
                "uimori_id": { "type": "string", "description": "action=audit 시 Uimori 서재에서 읽기 전용 임시 풀 후 감사할 리소스 ID" },
                "target_id": { "type": "string", "description": "uimori_id 별칭 (risu_unpack/risu_pack 호환)" },
                "resource_kind": {
                    "type": "string",
                    "enum": ["content", "prompt-preset"],
                    "description": "action=audit 시 리소스 종류 필터 또는 지정 (단건 uimori_id 생략 시 content→prompt-preset 자동 판별)"
                },
                "all_uimori": { "type": "boolean", "description": "action=audit 시 Uimori 서재 전체 항목을 임시 폴더에서 일괄 감사할지 여부 (기본 false)" },
                "base_url": { "type": "string", "description": "Uimori 서버 URL (생략 시 환경변수·레지스트리 자동 조회)" },
                "access_token": { "type": "string", "description": "Uimori 액세스 토큰 (선택; 가급적 token_env 환경변수 조회 권장)" },
                "token_env": { "type": "string", "description": "액세스 토큰 환경변수명 (기본 UIMORI_ACCESS_TOKEN)" },
                "message": { "type": "string", "description": "action=audit 시뮬레이션 입력 메시지 (기본 Hello)" },
                "run_lua": { "type": "boolean", "description": "action=audit 시 Lua 트리거 실행 여부 (기본 true)" },
                "include_var_refs": { "type": "boolean", "description": "diagnose 결과에 전체 변수 위치 맵(var_references) 포함 여부 (기본 false, 요약 var_count만 반환)" },
                "var_name": { "type": "string", "description": "특정 변수명의 참조 위치만 필터링 조회 (지정 시 해당 변수 var_references 자동 포함)" },
                "severity": {
                    "type": "string",
                    "enum": ["error", "warning", "info"],
                    "description": "diagnose 결과 findings 심각도 필터"
                },
                "section": { "type": "string", "description": "diagnose 결과 findings 섹션 필터 (예: cbs, lua, regex, assets, lorebook)" },
                "limit": { "type": "integer", "description": "diagnose findings 또는 audit warnings 최대 반환 개수 (audit 생략 시 전체 경고 반환)" },
                "offset": { "type": "integer", "description": "diagnose findings 페이지네이션 시작 오프셋 (기본 0)" },
                "summary_only": { "type": "boolean", "description": "diagnose 시 findings 배열을 생략하고 요약 카운트만 반환할지 여부 (기본 false)" },
                "only_issues": { "type": "boolean", "description": "배치 diagnose/roundtrip/audit에서 이슈가 있는 항목만 상세 반환할지 여부 (기본 false)" },
                "left_path": { "type": "string", "description": "diff 기준(좌측) 아카이브 또는 공방 경로" },
                "right_path": { "type": "string", "description": "diff 비교(우측) 아카이브 또는 공방 경로" }
            }
        }
    })
}

fn risu_refactor_tool() -> Value {
    let renames_schema = json!({
        "type": "array",
        "description": "배치 변수명 변경 목록 ([{ old_name, new_name }])",
        "items": {
            "type": "object",
            "properties": {
                "old_name": { "type": "string" },
                "new_name": { "type": "string" }
            },
            "required": ["old_name", "new_name"]
        }
    });
    json!({
        "name": McpTool::RisuRefactor.name(),
        "description": "공방 전체(variables.txt, toggles.txt, CBS, 정규식, Lua AST, 트리거 조건)의 변수명을 안전하게 일괄 변경합니다. dry_run: true로 디스크 수정 없이 영향 파일과 건수를 미리 확인할 수 있습니다.",
        "annotations": {
            "title": "Refactor Workspace Variables",
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["rename_variable"],
                    "description": "수행할 리팩터링 작업 (기본 rename_variable)"
                },
                "workspace_dir": { "type": "string", "description": "공방 폴더 경로" },
                "old_name": { "type": "string", "description": "단건 변경 시 기존 변수명" },
                "new_name": { "type": "string", "description": "단건 변경 시 새 변수명" },
                "renames": renames_schema,
                "dry_run": { "type": "boolean", "description": "true이면 디스크에 저장하지 않고 변경될 파일과 치환 건수만 미리 계산 (기본 false)" }
            },
            "required": ["workspace_dir"]
        }
    })
}

fn risu_unpack_tool() -> Value {
    json!({
        "name": McpTool::RisuUnpack.name(),
        "description": "아카이브(.charx/.risum/.risup/PNG/JSON)나 Uimori 항목을 평문 공방 폴더로 준비하거나 새 공방을 만듭니다. 기존 비어 있지 않은 폴더 덮어쓰기는 overwrite: true가 필요합니다. action: unpack | init | uimori_list | uimori_pull",
        "annotations": {
            "title": "Unpack, Init & Pull Workspace",
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true
        },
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
                "workspace_dir": { "type": "string", "description": "target_dir 별칭" },
                "verify": { "type": "boolean", "description": "unpack 후 왕복 무결성 검증 여부 (기본 true)" },
                "overwrite": { "type": "boolean", "description": "기존 공방을 같은 상위 폴더에 백업하고 교체 (기본 false, 일반 폴더 교체 불가)" },
                "dry_run": { "type": "boolean", "description": "true이면 디스크에 쓰지 않고 대상 경로·덮어쓰기 여부만 사전 점검 (기본 false)" },
                "kind": {
                    "type": "string",
                    "enum": ["charx", "risum", "risup"],
                    "description": "init 시 생성할 아티팩트 종류 (기본 charx)"
                },
                "name": { "type": "string", "description": "init 시 작품 표시 이름 (기본 '새 작품')" },
                "base_url": { "type": "string", "description": "Uimori 서버 URL (생략 시 UIMORI_URL, UIMORI_PUBLIC_ORIGIN 또는 http://127.0.0.1:4310)" },
                "access_token": { "type": "string", "description": "Uimori 액세스 토큰 (선택; 가급적 token_env 환경변수 조회 권장)" },
                "token_env": { "type": "string", "description": "액세스 토큰 환경변수명 (기본 UIMORI_ACCESS_TOKEN)" },
                "resource_kind": {
                    "type": "string",
                    "enum": ["content", "prompt-preset"],
                    "description": "uimori_list 필터 또는 uimori_pull 리소스 종류 (uimori_pull 생략 시 content→prompt-preset 자동 판별)"
                },
                "target_id": { "type": "string", "description": "uimori_pull 대상 리소스 ID" },
                "uimori_id": { "type": "string", "description": "target_id 별칭 (risu_diagnose 호환)" },
                "query": { "type": "string", "description": "uimori_list 시 제목·ID·부제목 부분 일치 검색어" }
            }
        }
    })
}

fn risu_pack_tool() -> Value {
    json!({
        "name": McpTool::RisuPack.name(),
        "description": "평문 공방 폴더를 원본 규격 아카이브로 제본하거나 Uimori 서재에 반영합니다. uimori_push는 expected_revision을 생략하면 서재의 최신 메타데이터를 유지한 채 즉시 인플레이스 반영하며(target_id로 직접 연결 가능), 배치 작업은 항목별 영수증을 반환합니다. action: pack | uimori_push",
        "annotations": {
            "title": "Pack Archive & Push to Uimori",
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": true
        },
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
                "access_token": { "type": "string", "description": "Uimori 액세스 토큰 (선택; 가급적 token_env 환경변수 조회 권장)" },
                "token_env": { "type": "string", "description": "액세스 토큰 환경변수명 (기본 UIMORI_ACCESS_TOKEN)" },
                "create_chat": { "type": "boolean", "description": "uimori_push 신규 등록 시 테스트 채팅방 생성 여부 (기본 false)" },
                "create_new": { "type": "boolean", "description": "uimori_push 시 기존 서재 연결을 무시하고 새 항목으로 별도 등록한 뒤 현재 공방을 연결 (기본 false)" },
                "force_rehash": { "type": "boolean", "description": "uimori_push 시 에셋 스탯 캐시를 무시하고 전체 SHA-256 재계산 여부 (기본 false)" },
                "keep_remote_assets": { "type": "boolean", "description": "uimori_push 인플레이스 갱신 시 로컬 assets/를 건너뛰고 원격 서재의 기존 에셋을 그대로 유지할지 여부 (기본 false)" },
                "allow_empty_assets": { "type": "boolean", "description": "uimori_push 인플레이스 갱신 시 로컬 assets/가 비어 있을 때 원격 에셋을 의도적으로 모두 비울지 여부 (기본 false)" },
                "content_kind": { "type": "string", "enum": ["bot", "persona", "module"], "description": "uimori_push 신규 등록 시 콘텐츠 종류 지정 (생략 시 uifumi.yaml의 uimori_kind 또는 기본값 사용)" },
                "target_id": { "type": "string", "description": "uimori_push 시 지정한 기존 서재 리소스 ID에 직접 인플레이스 반영하고 연결 파일을 갱신" },
                "uimori_id": { "type": "string", "description": "target_id 별칭 (risu_diagnose/risu_unpack 호환)" },
                "expected_revision": { "type": "integer", "description": "uimori_push 인플레이스 갱신 시 선택적 리비전 충돌 검사(생략 시 최신 원격 리비전 위로 즉시 반영, 지정 시 불일치하면 차단)" },
                "dry_run": { "type": "boolean", "description": "true이면 디스크나 서재에 쓰지 않고 제본 크기·대상 리비전·변경 에셋 수만 사전 점검 (기본 false)" }
            }
        }
    })
}

fn risu_assets_tool() -> Value {
    json!({
        "name": McpTool::RisuAssets.name(),
        "description": "공방 에셋의 조회(list)·이미지 프리뷰(preview: 썸네일/원본·배치)·입고(import: 파일 경로/base64)·WebP 최적화(optimize_webp)·이름 변경(rename)·삭제(delete)와 이미지 출력 규칙 분석/반영(analyze_wizard/apply_wizard)을 수행합니다.",
        "annotations": {
            "title": "Manage & Preview Assets",
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": false
        },
        "inputSchema": {
            "type": "object",
            "properties": {
                "workspace_dir": { "type": "string", "description": "공방 폴더 경로" },
                "action": {
                    "type": "string",
                    "enum": ["list", "preview", "optimize_webp", "analyze_wizard", "apply_wizard", "import", "rename", "delete"],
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
                "items": {
                    "type": "array",
                    "description": "import 시 인라인 바이트 입고 목록 ([{ filename, data_base64 }]) — raw base64 및 data:...;base64,... URI 지원",
                    "items": {
                        "type": "object",
                        "properties": {
                            "filename": { "type": "string" },
                            "data_base64": { "type": "string" }
                        },
                        "required": ["filename", "data_base64"]
                    }
                },
                "subdir": {
                    "type": "string",
                    "description": "import 저장 또는 list 필터링 대상 하위 폴더 (기본 other; icon/background/other 외 안전한 상대 하위 경로 허용)"
                },
                "mode": {
                    "type": "string",
                    "enum": ["thumbnail", "full"],
                    "description": "preview 이미지 모드 (기본 thumbnail: 256px WebP 썸네일, full: 원본 해상도·포맷 그대로 반환)"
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
                    "description": "단건 preview/rename/delete 대상 공방 상대 경로 (예: assets/other/smile.png)"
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
                    "description": "배치 preview 또는 delete 대상 공방 상대 경로 목록"
                },
                "query": {
                    "type": "string",
                    "description": "list 시 파일명·경로 부분 일치 검색어"
                },
                "limit": {
                    "type": "integer",
                    "description": "list 최대 반환 개수"
                },
                "offset": {
                    "type": "integer",
                    "description": "list 페이지네이션 시작 오프셋 (기본 0)"
                },
                "dry_run": {
                    "type": "boolean",
                    "description": "true이면 optimize_webp/apply_wizard/import/rename/delete 실행 전 영향 대상만 미리 계산 (기본 false)"
                }
            },
            "required": ["workspace_dir", "action"]
        }
    })
}

fn danbooru_tag_tool() -> Value {
    json!({
        "name": McpTool::DanbooruTag.name(),
        "description": "오프라인 Danbooru 태그 사전에서 태그를 검색하거나 유효성 및 유사 태그를 검증합니다. action: search(query 또는 queries, category?, limit?) | validate(tags)",
        "annotations": {
            "title": "Search & Validate Danbooru Tags",
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        },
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
                "limit": { "type": "integer", "description": "search 최대 반환 개수 (기본 20, 최대 1000)" }
            },
            "required": ["action"]
        }
    })
}

fn tool_definitions() -> Value {
    Value::Array(McpTool::ALL.into_iter().map(McpTool::definition).collect())
}

fn resolve_uimori_auth(
    base_url: Option<&str>,
    access_token: Option<&str>,
    token_env: Option<&str>,
) -> (String, Option<String>) {
    (
        crate::uimori_env::resolve_uimori_url(base_url),
        crate::uimori_env::resolve_uimori_token(access_token, token_env),
    )
}

#[cfg(test)]
fn call_tool(name: &str, args: &Value) -> Result<Value, String> {
    let tool = McpTool::from_name(name).ok_or_else(|| format!("등록되지 않은 도구입니다: {name}"))?;
    tool.call(args).map(|out| out.payload)
}

fn jsonrpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn is_valid_jsonrpc_id(val: &Value) -> bool {
    matches!(val, Value::String(_) | Value::Number(_) | Value::Null)
}

fn handle_jsonrpc_line(
    trimmed: &str,
    negotiated_version: &mut String,
) -> io::Result<Option<Value>> {
    let req = match serde_json::from_str::<Value>(trimmed) {
        Ok(val) => val,
        Err(err) => {
            return Ok(Some(jsonrpc_error(
                Value::Null,
                -32700,
                format!("JSON 파싱 오류: {err}"),
            )));
        }
    };

    let Some(req_obj) = req.as_object() else {
        return Ok(Some(jsonrpc_error(
            Value::Null,
            -32600,
            "유효하지 않은 JSON-RPC 요청입니다(객체여야 합니다).",
        )));
    };

    let has_id = req_obj.contains_key("id");
    let id_val = req_obj.get("id").cloned().unwrap_or(Value::Null);
    if has_id && !is_valid_jsonrpc_id(&id_val) {
        return Ok(Some(jsonrpc_error(
            Value::Null,
            -32600,
            "유효하지 않은 JSON-RPC id 타입입니다.",
        )));
    }

    let version_ok = req_obj
        .get("jsonrpc")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "2.0");
    let method_opt = req_obj
        .get("method")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty());

    if !version_ok || method_opt.is_none() {
        return Ok(Some(jsonrpc_error(
            if has_id { id_val } else { Value::Null },
            -32600,
            "유효하지 않은 JSON-RPC 2.0 요청입니다(jsonrpc=\"2.0\" 및 문자열 method 필수).",
        )));
    }

    if !has_id {
        return Ok(None);
    }

    let method = method_opt.expect("checked is_some");
    let params = req_obj.get("params").cloned().unwrap_or(Value::Null);

    let response = match method {
        "initialize" => {
            if !params.is_null() && !params.is_object() {
                return Ok(Some(jsonrpc_error(
                    id_val,
                    -32602,
                    "initialize params는 객체여야 합니다.",
                )));
            }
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
            let Some(params_obj) = params.as_object() else {
                return Ok(Some(jsonrpc_error(
                    id_val,
                    -32602,
                    "tools/call params는 객체여야 합니다.",
                )));
            };
            let Some(tool_name) = params_obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Ok(Some(jsonrpc_error(
                    id_val,
                    -32602,
                    "tools/call params.name 문자열이 필요합니다.",
                )));
            };
            let Some(tool) = McpTool::from_name(tool_name) else {
                return Ok(Some(jsonrpc_error(
                    id_val,
                    -32602,
                    format!("등록되지 않은 도구입니다: {tool_name}"),
                )));
            };
            let args = match params_obj.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Ok(Some(jsonrpc_error(
                        id_val,
                        -32602,
                        "tools/call params.arguments는 JSON 객체여야 합니다.",
                    )));
                }
            };

            let call_res = catch_unwind(AssertUnwindSafe(|| tool.call(&args)));
            match call_res {
                Ok(Ok(op_out)) => {
                    let compact =
                        serde_json::to_string(&op_out.payload).map_err(io::Error::other)?;
                    let mut content = vec![json!({
                        "type": "text",
                        "text": compact
                    })];
                    for img in op_out.images {
                        content.push(json!({
                            "type": "image",
                            "data": img.data_base64,
                            "mimeType": img.mime_type
                        }));
                    }
                    let mut result = json!({ "content": content });
                    if supports_structured_content(negotiated_version) && op_out.payload.is_object()
                    {
                        if let Some(obj) = result.as_object_mut() {
                            obj.insert("structuredContent".into(), op_out.payload);
                        }
                    }
                    json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "result": result
                    })
                }
                Ok(Err(msg)) => json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": {
                        "isError": true,
                        "content": [{ "type": "text", "text": msg }]
                    }
                }),
                Err(_) => jsonrpc_error(
                    id_val,
                    -32603,
                    format!("도구({tool_name}) 실행 중 예기치 않은 내부 오류가 발생했습니다."),
                ),
            }
        }
        _ => jsonrpc_error(
            id_val,
            -32601,
            format!("지원하지 않는 메서드입니다: {method}"),
        ),
    };

    Ok(Some(response))
}

enum BoundedLine {
    Eof,
    Line(String),
    TooLarge,
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<BoundedLine> {
    let mut buf = Vec::new();
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() && !exceeded {
                return Ok(BoundedLine::Eof);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=nl_pos];
            if !exceeded {
                if buf.len() + chunk.len() > max_bytes {
                    exceeded = true;
                    buf.clear();
                } else {
                    buf.extend_from_slice(chunk);
                }
            }
            reader.consume(nl_pos + 1);
            break;
        } else {
            let len = available.len();
            if !exceeded {
                if buf.len() + len > max_bytes {
                    exceeded = true;
                    buf.clear();
                } else {
                    buf.extend_from_slice(available);
                }
            }
            reader.consume(len);
        }
    }
    if exceeded {
        return Ok(BoundedLine::TooLarge);
    }
    String::from_utf8(buf)
        .map(BoundedLine::Line)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn run_stdio_server() -> io::Result<()> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = io::stdout();
    let mut negotiated_version = DEFAULT_PROTOCOL_VERSION.to_string();

    loop {
        let line = match read_bounded_line(&mut reader, MAX_MCP_LINE_BYTES)? {
            BoundedLine::Eof => break,
            BoundedLine::TooLarge => {
                let err_resp = jsonrpc_error(
                    Value::Null,
                    -32600,
                    format!("요청 라인 크기가 허용 한도({MAX_MCP_LINE_BYTES} bytes)를 초과했습니다."),
                );
                let encoded = serde_json::to_string(&err_resp).map_err(io::Error::other)?;
                if let Err(err) = writeln!(stdout, "{encoded}").and_then(|_| stdout.flush()) {
                    if err.kind() == io::ErrorKind::BrokenPipe {
                        return Ok(());
                    }
                    return Err(err);
                }
                continue;
            }
            BoundedLine::Line(s) => s,
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(response) = handle_jsonrpc_line(trimmed, &mut negotiated_version)? {
            let encoded = serde_json::to_string(&response).map_err(io::Error::other)?;
            if let Err(err) = writeln!(stdout, "{encoded}").and_then(|_| stdout.flush()) {
                if err.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(err);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Cursor;

    #[test]
    fn invalid_json_and_protocol_errors_return_standard_jsonrpc_codes() {
        let mut ver = DEFAULT_PROTOCOL_VERSION.to_string();
        let resp = handle_jsonrpc_line("{broken", &mut ver).unwrap().unwrap();
        assert_eq!(resp["error"]["code"], json!(-32700));
        assert_eq!(resp["id"], Value::Null);

        let batch = handle_jsonrpc_line("[1,2,3]", &mut ver).unwrap().unwrap();
        assert_eq!(batch["error"]["code"], json!(-32600));

        let bad_ver = handle_jsonrpc_line(
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert_eq!(bad_ver["error"]["code"], json!(-32600));

        let unknown_tool = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert_eq!(unknown_tool["error"]["code"], json!(-32602));

        let bad_args = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"danbooru_tag","arguments":"nope"}}"#,
            &mut ver,
        )
        .unwrap()
        .unwrap();
        assert_eq!(bad_args["error"]["code"], json!(-32602));

        let notif = handle_jsonrpc_line(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            &mut ver,
        )
        .unwrap();
        assert!(notif.is_none());
    }

    #[test]
    fn bounded_line_reader_rejects_oversized_line_and_recovers_next_line() {
        let input = format!("{}\n{{\"ok\":true}}\n", "x".repeat(128));
        let mut cur = Cursor::new(input.into_bytes());
        assert!(matches!(
            read_bounded_line(&mut cur, 64).unwrap(),
            BoundedLine::TooLarge
        ));
        match read_bounded_line(&mut cur, 64).unwrap() {
            BoundedLine::Line(s) => assert_eq!(s.trim(), r#"{"ok":true}"#),
            _ => panic!("expected next valid line"),
        }
        assert!(matches!(
            read_bounded_line(&mut cur, 64).unwrap(),
            BoundedLine::Eof
        ));
    }

    #[test]
    fn protocol_version_negotiation_controls_object_structured_content() {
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
        assert!(call_new["result"]["structuredContent"].is_object());
        assert_eq!(call_new["result"]["structuredContent"]["count"], json!(1));
    }

    #[test]
    fn schema_properties_match_strict_request_structs_with_deny_unknown_fields() {
        let sample_for_schema = |prop: &Value| -> Value {
            match prop.get("type").and_then(Value::as_str) {
                Some("string") => prop
                    .get("enum")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .cloned()
                    .unwrap_or_else(|| json!("sample")),
                Some("boolean") => json!(false),
                Some("integer") => json!(1),
                Some("array") => json!([]),
                Some("object") => {
                    if let Some(req) = prop.get("required").and_then(Value::as_array) {
                        let mut m = serde_json::Map::new();
                        for r in req {
                            if let Some(k) = r.as_str() {
                                m.insert(k.into(), json!("sample"));
                            }
                        }
                        Value::Object(m)
                    } else {
                        json!({})
                    }
                }
                _ => Value::Null,
            }
        };

        for tool in McpTool::ALL {
            let def = tool.definition();
            let props = def["inputSchema"]["properties"]
                .as_object()
                .expect("tool inputSchema.properties must be object");
            let mut full_obj = serde_json::Map::new();
            for (k, prop) in props {
                full_obj.insert(k.clone(), sample_for_schema(prop));
            }
            let sample_val = Value::Object(full_obj);
            match tool {
                McpTool::RisuUnpack => {
                    serde_json::from_value::<UnpackOpRequest>(sample_val).unwrap();
                }
                McpTool::RisuPack => {
                    serde_json::from_value::<PackOpRequest>(sample_val).unwrap();
                }
                McpTool::RisuDiagnose => {
                    serde_json::from_value::<DiagnoseOpRequest>(sample_val).unwrap();
                }
                McpTool::RisuRefactor => {
                    serde_json::from_value::<RefactorOpRequest>(sample_val).unwrap();
                }
                McpTool::RisuSimulate => {
                    serde_json::from_value::<SimulateOpRequest>(sample_val).unwrap();
                }
                McpTool::RisuAssets => {
                    serde_json::from_value::<AssetsOpRequest>(sample_val).unwrap();
                }
                McpTool::DanbooruTag => {
                    serde_json::from_value::<DanbooruOpRequest>(sample_val).unwrap();
                }
            }

            let bad = tool
                .call(&json!({ "__nonexistent_typo_field__": 123 }))
                .unwrap_err();
            assert!(
                bad.contains("파싱 오류") || bad.contains("unknown field"),
                "tool {} did not reject unknown field: {bad}",
                tool.name()
            );
        }
    }

    #[test]
    fn tool_schemas_expose_seven_annotated_tools_and_support_extended_workflows() {
        let tools = tool_definitions();
        let list = tools.as_array().unwrap();
        let actual_names: Vec<&str> = list
            .iter()
            .map(|t| t["name"].as_str().expect("MCP tool must have string name"))
            .collect();
        let expected_names: Vec<&str> = McpTool::ALL.into_iter().map(McpTool::name).collect();
        assert_eq!(
            actual_names, expected_names,
            "Uifumi MCP must expose exactly the 7 domain tools"
        );
        for tool in McpTool::ALL {
            assert_eq!(McpTool::from_name(tool.name()), Some(tool));
        }
        assert_eq!(McpTool::from_name("read_file"), None);
        for tool in list {
            assert!(tool["description"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()));
            assert_eq!(tool["inputSchema"]["type"], json!("object"));
            let ann = tool["annotations"]
                .as_object()
                .expect("every tool must declare annotations");
            assert!(ann.get("readOnlyHint").and_then(Value::as_bool).is_some());
            assert!(ann.get("destructiveHint").and_then(Value::as_bool).is_some());
        }

        let stage = tempfile::tempdir().unwrap();
        let root = stage.path();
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
        // overwrite: false must protect existing workspace
        let ow_err = call_tool(
            "risu_unpack",
            &json!({
                "action": "init",
                "target_dir": ws_a.to_string_lossy(),
                "kind": "charx",
                "name": "BotA"
            }),
        )
        .unwrap_err();
        assert!(ow_err.contains("overwrite: true"));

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

        // inspect 1-call workspace overview
        let inspected = call_tool(
            "risu_diagnose",
            &json!({ "action": "inspect", "workspace_dir": ws_a.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(inspected["manifest"]["name"], json!("BotA"));
        assert!(inspected["counts"].is_object());

        // risu_refactor dry_run + apply
        let dry_ref = call_tool(
            "risu_refactor",
            &json!({
                "workspace_dir": ws_a.to_string_lossy(),
                "old_name": "hp",
                "new_name": "health",
                "dry_run": true
            }),
        )
        .unwrap();
        assert_eq!(dry_ref["dry_run"], json!(true));
        assert_eq!(dry_ref["occurrences"], json!(2));
        assert!(fs::read_to_string(ws_a.join("variables.txt"))
            .unwrap()
            .contains("hp=100"));

        let applied_ref = call_tool(
            "risu_refactor",
            &json!({
                "workspace_dir": ws_a.to_string_lossy(),
                "old_name": "hp",
                "new_name": "health"
            }),
        )
        .unwrap();
        assert_eq!(applied_ref["occurrences"], json!(2));
        assert!(fs::read_to_string(ws_a.join("variables.txt"))
            .unwrap()
            .contains("health=100"));

        // risu_diagnose(action=rename_variable) must redirect cleanly
        let redir_err = call_tool(
            "risu_diagnose",
            &json!({ "action": "rename_variable", "workspace_dir": ws_a.to_string_lossy() }),
        )
        .unwrap_err();
        assert!(redir_err.contains("risu_refactor"));

        // risu_simulate(action=regex)
        let rx_res = call_tool(
            "risu_simulate",
            &json!({
                "action": "regex",
                "workspace_dir": ws_a.to_string_lossy(),
                "sample_text": "hello world",
                "rule": { "in": "world", "out": "HP={{getvar::health}}", "flag": "g" }
            }),
        )
        .unwrap();
        assert_eq!(rx_res["output"], json!("hello HP=100"));
        assert_eq!(rx_res["changed"], json!(true));

        // risu_simulate(action=test) with 0 scenarios must fail
        let zero_test = call_tool(
            "risu_simulate",
            &json!({ "action": "test", "workspace_dir": ws_a.to_string_lossy() }),
        )
        .unwrap_err();
        assert!(zero_test.contains("시나리오"));

        // risu_assets list must be JSON object
        let assets_list = call_tool(
            "risu_assets",
            &json!({ "workspace_dir": ws_a.to_string_lossy(), "action": "list" }),
        )
        .unwrap();
        assert!(assets_list.is_object());
        assert_eq!(assets_list["count"], json!(0));

        // danbooru_tag validate & search must be JSON objects
        let val_res = call_tool(
            "danbooru_tag",
            &json!({ "action": "validate", "tags": ["smile"] }),
        )
        .unwrap();
        assert!(val_res.is_object());
        assert_eq!(val_res["count"], json!(1));
    }
}
