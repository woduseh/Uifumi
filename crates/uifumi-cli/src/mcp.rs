use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use uifumi_core::ops::{
    execute_assets_op, execute_danbooru_op, execute_diagnose_op_with_auth, execute_pack_op,
    execute_simulate_op, execute_unpack_op, AssetsOpRequest, DanbooruOpRequest, DiagnoseOpRequest,
    PackOpRequest, SimulateOpRequest, UnpackOpRequest,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpTool {
    RisuUnpack,
    RisuPack,
    RisuDiagnose,
    RisuSimulate,
    RisuAssets,
    DanbooruTag,
}

impl McpTool {
    const ALL: [Self; 6] = [
        Self::RisuUnpack,
        Self::RisuPack,
        Self::RisuDiagnose,
        Self::RisuSimulate,
        Self::RisuAssets,
        Self::DanbooruTag,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::RisuUnpack => "risu_unpack",
            Self::RisuPack => "risu_pack",
            Self::RisuDiagnose => "risu_diagnose",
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
            Self::RisuSimulate => risu_simulate_tool(),
            Self::RisuAssets => risu_assets_tool(),
            Self::DanbooruTag => danbooru_tag_tool(),
        }
    }

    fn call(self, args: &Value) -> Result<Value, String> {
        let name = self.name();
        let parse_err = |e: serde_json::Error| format!("도구 인자 파싱 오류({name}): {e}");
        match self {
            Self::RisuUnpack => {
                let req: UnpackOpRequest = serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_unpack_op(req, resolve_uimori_auth)
            }
            Self::RisuPack => {
                let req: PackOpRequest = serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_pack_op(req, resolve_uimori_auth)
            }
            Self::RisuDiagnose => {
                let req: DiagnoseOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_diagnose_op_with_auth(req, resolve_uimori_auth)
            }
            Self::RisuSimulate => {
                let req: SimulateOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_simulate_op(req)
            }
            Self::RisuAssets => {
                let req: AssetsOpRequest = serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_assets_op(req)
            }
            Self::DanbooruTag => {
                let req: DanbooruOpRequest =
                    serde_json::from_value(args.clone()).map_err(parse_err)?;
                execute_danbooru_op(req)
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
    let cases_schema = json!({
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
                },
                "chat_history": { "type": "array", "items": { "type": "object" } },
                "persona_prompt": { "type": "string" },
                "author_note": { "type": "string" },
                "scan_depth": { "type": "integer" },
                "enable_recursion": { "type": "boolean" },
                "seed": { "type": "integer" }
            }
        }
    });
    json!({
        "name": McpTool::RisuSimulate.name(),
        "description": "공방(.charx/.risum/.risup)의 Lua 트리거, 멀티턴 로어북(스캔 깊이·확률·재귀), 역할별 프롬프트 조립, 1·2차 CBS, 정규식 결과를 단건/배치(cases)로 확인하거나 선언형 멀티턴 시나리오 테스트(.uifumi/tests/*.yaml 또는 inline scenarios)를 실행합니다. action: run(기본) | test",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["run", "test"],
                    "description": "수행할 작업 (기본 run: 시뮬레이션 실행, test: .uifumi/tests/*.yaml 또는 scenarios 멀티턴 테스트)"
                },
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
                "chat_history": chat_history_schema,
                "persona_prompt": { "type": "string", "description": "유저 페르소나 프롬프트({{persona}}·프롬프트 컴파일용)" },
                "author_note": { "type": "string", "description": "작가 노트 프롬프트" },
                "scan_depth": { "type": "integer", "description": "로어북 키워드 스캔 대화 깊이 (기본 10)" },
                "enable_recursion": { "type": "boolean", "description": "로어북 재귀 스캔 활성화 여부 (기본 false)" },
                "seed": { "type": "integer", "description": "결정적 주사위·랜덤·로어북 확률용 시드 (기본 0)" },
                "include_all_stages": { "type": "boolean", "description": "변화가 없는 중간 텍스트 단계(before_text/after_lua/after_cbs)까지 모두 포함할지 여부 (기본 false)" },
                "suite_path": { "type": "string", "description": "action=test 시 특정 스위트 YAML 파일 또는 폴더 경로 (생략 시 .uifumi/tests/*.yaml 자동 탐색)" },
                "scenarios": {
                    "type": "array",
                    "description": "action=test 시 파일 대신 직접 전달할 인라인 멀티턴 시나리오 목록",
                    "items": { "type": "object" }
                },
                "cases": cases_schema
            },
            "required": ["workspace_dir"]
        }
    })
}

fn risu_diagnose_tool() -> Value {
    let renames_schema = json!({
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
    });
    json!({
        "name": McpTool::RisuDiagnose.name(),
        "description": "공방·아카이브의 정적 오류 진단, 무손실 왕복 검증, 원샷 통합 감사(doctor+diagnose+simulate+test), 구조 비교, 전역 변수명 변경을 수행합니다. action: diagnose | roundtrip | audit(workspace_dir|targets|root_dir|uimori_id|all_uimori) | diff | rename_variable",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["diagnose", "roundtrip", "audit", "diff", "rename_variable"],
                    "description": "수행할 작업 (기본 diagnose)"
                },
                "workspace_dir": { "type": "string", "description": "단건 공방 폴더 경로" },
                "workspace_dirs": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "배치 진단·왕복 검증·감사할 공방 폴더 경로 목록"
                },
                "root_dir": { "type": "string", "description": "하위 공방(uifumi.yaml)을 자동 탐색해 일괄 진단·왕복 검증·감사할 루트 폴더 경로" },
                "archive_path": { "type": "string", "description": "단건 roundtrip 검증할 아카이브 경로" },
                "targets": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "배치 roundtrip/audit 대상 아카이브 또는 공방 경로 목록"
                },
                "uimori_id": { "type": "string", "description": "action=audit 시 Uimori 서재에서 읽기 전용 임시 풀 후 감사할 리소스 ID" },
                "resource_kind": {
                    "type": "string",
                    "enum": ["content", "prompt-preset"],
                    "description": "action=audit 시 uimori_id/all_uimori 리소스 종류 필터"
                },
                "all_uimori": { "type": "boolean", "description": "action=audit 시 Uimori 서재 전체 항목을 임시 폴더에서 일괄 감사할지 여부 (기본 false)" },
                "base_url": { "type": "string", "description": "Uimori 서버 URL (생략 시 환경변수·레지스트리 자동 조회)" },
                "access_token": { "type": "string", "description": "Uimori 액세스 토큰 (생략 시 token_env 자동 조회)" },
                "token_env": { "type": "string", "description": "액세스 토큰 환경변수명 (기본 UIMORI_ACCESS_TOKEN)" },
                "message": { "type": "string", "description": "action=audit 시뮬레이션 입력 메시지 (기본 Hello)" },
                "run_lua": { "type": "boolean", "description": "action=audit 시 Lua 트리거 실행 여부 (기본 true)" },
                "include_var_refs": { "type": "boolean", "description": "diagnose 결과에 전체 변수 위치 맵(var_references) 포함 여부 (기본 false, 요약 var_count만 반환)" },
                "var_name": { "type": "string", "description": "특정 변수명의 참조 위치만 필터링 조회 (지정 시 해당 변수 var_references 자동 포함)" },
                "only_issues": { "type": "boolean", "description": "배치 diagnose/roundtrip/audit에서 이슈가 있는 항목만 상세 반환할지 여부 (기본 false)" },
                "left_path": { "type": "string", "description": "diff 기준(좌측) 아카이브 또는 공방 경로" },
                "right_path": { "type": "string", "description": "diff 비교(우측) 아카이브 또는 공방 경로" },
                "old_name": { "type": "string", "description": "rename_variable 기존 변수명" },
                "new_name": { "type": "string", "description": "rename_variable 새 변수명" },
                "renames": renames_schema
            }
        }
    })
}

fn risu_unpack_tool() -> Value {
    json!({
        "name": McpTool::RisuUnpack.name(),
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
    })
}

fn risu_pack_tool() -> Value {
    json!({
        "name": McpTool::RisuPack.name(),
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
                "force_rehash": { "type": "boolean", "description": "uimori_push 시 에셋 스탯 캐시를 무시하고 전체 SHA-256 재계산 여부 (기본 false)" },
                "content_kind": { "type": "string", "enum": ["bot", "persona", "module"], "description": "uimori_push 신규 등록 시 콘텐츠 종류 지정 (생략 시 uifumi.yaml의 uimori_kind 또는 기본값 사용)" }
            }
        }
    })
}

fn risu_assets_tool() -> Value {
    json!({
        "name": McpTool::RisuAssets.name(),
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
    })
}

fn danbooru_tag_tool() -> Value {
    json!({
        "name": McpTool::DanbooruTag.name(),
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

fn call_tool(name: &str, args: &Value) -> Result<Value, String> {
    let tool = McpTool::from_name(name).ok_or_else(|| format!("등록되지 않은 도구입니다: {name}"))?;
    tool.call(args)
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
        let actual_names: Vec<&str> = list
            .iter()
            .map(|t| t["name"].as_str().expect("MCP tool must have string name"))
            .collect();
        let expected_names: Vec<&str> = McpTool::ALL.into_iter().map(McpTool::name).collect();
        assert_eq!(
            actual_names, expected_names,
            "Uifumi MCP must expose exactly the 6 domain tools (leave file read/write/search to the agent's built-in tools)"
        );
        for tool in McpTool::ALL {
            assert_eq!(McpTool::from_name(tool.name()), Some(tool));
        }
        assert_eq!(McpTool::from_name("read_file"), None);
        for tool in list {
            assert!(
                tool["description"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty()),
                "MCP tool {} must have a non-empty description",
                tool["name"]
            );
            assert_eq!(
                tool["inputSchema"]["type"],
                json!("object"),
                "MCP tool {} must declare an object inputSchema",
                tool["name"]
            );
        }

        let err = call_tool(
            "risu_assets",
            &json!({ "workspace_dir": ".", "action": "import", "source_paths": [] }),
        )
        .unwrap_err();
        assert!(err.contains("source_paths"));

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

        let batch_audit = call_tool(
            "risu_diagnose",
            &json!({ "action": "audit", "root_dir": root.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(batch_audit["ok"], true);
        assert_eq!(batch_audit["total"], 2);
        assert_eq!(batch_audit["passed"], 2);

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

        let sim_test = call_tool(
            "risu_simulate",
            &json!({
                "action": "test",
                "workspace_dir": ws_a.to_string_lossy(),
                "scenarios": [{
                    "name": "inline_hp_check",
                    "turns": [{
                        "user": "hello",
                        "expect": {
                            "vars": { "hp": "100" },
                            "output_contains": ["HP=100"],
                            "no_unexpanded_cbs": true
                        }
                    }]
                }]
            }),
        )
        .unwrap();
        assert_eq!(sim_test["ok"], true);
        assert_eq!(sim_test["passed_scenarios"], 1);

        let batch_tags = call_tool(
            "danbooru_tag",
            &json!({ "action": "search", "queries": ["long_hair", "smile"], "limit": 2 }),
        )
        .unwrap();
        assert_eq!(batch_tags["results"]["long_hair"][0]["name"], "long_hair");
        assert_eq!(batch_tags["results"]["smile"][0]["name"], "smile");
    }
}
