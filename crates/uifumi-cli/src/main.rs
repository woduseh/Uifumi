mod mcp;
mod serve;

use clap::{Parser, Subcommand, ValueEnum};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};
use uifumi_core::{
    assets::optimize_assets_webp_with_options,
    diagnose::{diagnose_workspace, diagnose_workspaces_parallel, discover_workspaces},
    diff::{diff_targets, format_diff_report_text},
    doctor::{
        format_roundtrip_report_text, verify_targets_roundtrip_parallel,
    },
    ops::{execute_diagnose_op, execute_unpack_op, UnpackOpRequest},
    refactor::{rename_workspace_variable_scoped, RenameScope},
    simulate::{simulate_workspace, SimChatMessage, SimulateRequest},
    test_runner::{format_test_report_text, run_workspace_tests},
    uimori::{
        list_uimori_library, push_to_uimori, push_to_uimori_as_new, resolve_uimori_token,
        resolve_uimori_url, PersonaSync, UimoriPushRequest,
    },
    watcher::{canonical_or_raw, normalize_rel},
    workspace::pack_from_dir,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliArtifactKind {
    Charx,
    Risum,
    Risup,
}

impl CliArtifactKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Charx => "charx",
            Self::Risum => "risum",
            Self::Risup => "risup",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliRegexMode {
    Editdisplay,
    Editoutput,
    Editinput,
    Editprocess,
    Edittrans,
}

impl CliRegexMode {
    fn as_str(self) -> &'static str {
        match self {
            CliRegexMode::Editdisplay => "editdisplay",
            CliRegexMode::Editoutput => "editoutput",
            CliRegexMode::Editinput => "editinput",
            CliRegexMode::Editprocess => "editprocess",
            CliRegexMode::Edittrans => "edittrans",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliLuaEvent {
    Start,
    Input,
    Output,
    Display,
    Request,
    Button,
    Form,
    Manual,
    Editdisplay,
    Editinput,
    Editoutput,
    Editprocess,
    Editrequest,
}

impl CliLuaEvent {
    fn as_str(self) -> &'static str {
        match self {
            CliLuaEvent::Start => "start",
            CliLuaEvent::Input => "input",
            CliLuaEvent::Output => "output",
            CliLuaEvent::Display => "display",
            CliLuaEvent::Request => "request",
            CliLuaEvent::Button => "button",
            CliLuaEvent::Form => "form",
            CliLuaEvent::Manual => "manual",
            CliLuaEvent::Editdisplay => "editdisplay",
            CliLuaEvent::Editinput => "editinput",
            CliLuaEvent::Editoutput => "editoutput",
            CliLuaEvent::Editprocess => "editprocess",
            CliLuaEvent::Editrequest => "editrequest",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliUimoriKind {
    Content,
    #[value(name = "prompt-preset")]
    PromptPreset,
}

impl CliUimoriKind {
    fn as_str(self) -> &'static str {
        match self {
            CliUimoriKind::Content => "content",
            CliUimoriKind::PromptPreset => "prompt-preset",
        }
    }
}

#[derive(Parser)]
#[command(
    name = "uifumi",
    version,
    about = "Uifumi — RisuAI 아티팩트 해체·제본·진단 CLI 및 MCP 서버"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// 아카이브나 캐릭터 카드 PNG·JSON을 해체합니다.
    ///
    /// RisuAI 채팅 JSON은 우이모리 대상 봇 메뉴의 ‘RisuAI 채팅 가져오기’로 불러오세요.
    /// RisuAI 사용자 페르소나 전용 PNG(persona)는 지원하지 않습니다.
    Unpack {
        /// 기존 공방을 같은 상위 폴더에 백업하고 새 공방으로 교체
        #[arg(long)]
        overwrite: bool,
        /// 원본 아카이브 파일 경로
        input: PathBuf,
        /// 해체 결과를 저장할 공방 폴더 경로
        target_dir: PathBuf,
        /// 해체 후 무손실 왕복 무결성 검증을 함께 수행
        #[arg(long)]
        verify: bool,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// 평문 공방 폴더를 원본 규격 아카이브로 제본합니다.
    Pack {
        /// 제본할 공방 폴더 경로
        workspace_dir: PathBuf,
        /// 출력 아카이브 파일 경로
        output: PathBuf,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// 새 평문 공방 폴더를 초기화합니다.
    Init {
        /// 기존 공방을 같은 상위 폴더에 백업하고 새 공방으로 교체
        #[arg(long)]
        overwrite: bool,
        /// 생성할 공방 폴더 경로
        workspace_dir: PathBuf,
        /// 아티팩트 종류
        #[arg(long, value_enum, default_value_t = CliArtifactKind::Charx)]
        kind: CliArtifactKind,
        /// 작품 표시 이름
        #[arg(long, default_value = "새 작품")]
        name: String,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// 공방 정적 진단(CBS·Lua·정규식·로어북·HTML·온보딩·에셋·변수·토글)을 단건 또는 병렬 일괄 수행합니다. 오류 발견 시 종료 코드 1을 반환합니다.
    Diagnose {
        /// 진단할 공방 폴더(또는 상위 폴더) 경로 목록
        #[arg(required = true)]
        targets: Vec<PathBuf>,
        /// 결과를 JSON 형식으로 출력
        #[arg(long)]
        json: bool,
    },
    /// 아카이브 또는 공방 폴더의 무손실 왕복 무결성을 검증합니다.
    Doctor {
        /// 검증할 아카이브 파일 또는 공방 폴더 경로 목록
        targets: Vec<PathBuf>,
        /// 결과를 JSON 배열 형식으로 출력
        #[arg(long)]
        json: bool,
    },
    /// 공방 폴더 또는 Uimori 서재 항목에 대해 doctor·diagnose·simulate·test를 한 번에 통합 감사합니다.
    Audit {
        /// 감사할 공방 폴더(또는 상위 폴더) 경로 목록
        targets: Vec<PathBuf>,
        /// Uimori 서재에서 읽기 전용 임시 풀 후 감사할 리소스 ID
        #[arg(long)]
        uimori_id: Option<String>,
        /// Uimori 리소스 종류 필터 (content | prompt-preset)
        #[arg(long, value_enum)]
        kind: Option<CliUimoriKind>,
        /// Uimori 서재 전체 항목을 임시 폴더에서 일괄 감사
        #[arg(long)]
        all_uimori: bool,
        /// Uimori 서버 기본 URL (생략 시 UIMORI_URL / UIMORI_PUBLIC_ORIGIN / http://127.0.0.1:4310)
        #[arg(long)]
        url: Option<String>,
        /// 액세스 토큰을 읽을 환경 변수 이름
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
        /// 시뮬레이션 입력 메시지
        #[arg(long, default_value = "Hello")]
        message: String,
        /// 샌드박스 Lua 트리거 실행 비활성화
        #[arg(long)]
        no_lua: bool,
        /// 실패·경고·미확장 CBS가 있는 항목만 출력
        #[arg(long)]
        only_issues: bool,
        /// 결과를 JSON 형식으로 출력
        #[arg(long)]
        json: bool,
    },
    /// Lua 트리거·로어북·CBS·정규식 파이프라인을 시뮬레이션합니다.
    Simulate {
        /// 표준 입력에서 사례 JSON 배열을 읽고 공방을 한 번만 로드 (--json 필요)
        #[arg(long, requires = "json")]
        cases_stdin: bool,
        /// 시뮬레이션할 공방 폴더 경로
        workspace_dir: PathBuf,
        /// 유저 입력 메시지
        #[arg(long, default_value = "")]
        message: String,
        /// 정규식 적용 모드
        #[arg(long, value_enum, default_value_t = CliRegexMode::Editdisplay)]
        mode: CliRegexMode,
        /// 유저 표시 이름
        #[arg(long, default_value = "User")]
        user_name: String,
        /// 변수 오버라이드 (KEY=VAL, 반복 지정 가능)
        #[arg(long = "var", value_name = "KEY=VAL")]
        vars: Vec<String>,
        /// 토글 오버라이드 (KEY=VAL, 반복 지정 가능)
        #[arg(long = "toggle", value_name = "KEY=VAL")]
        toggles: Vec<String>,
        /// 변환 대상 원문 (생략 시 .risup은 프롬프트 블록 전체, .charx는 첫 메시지, .risum은 background.html 자동 사용)
        #[arg(long)]
        input: Option<String>,
        /// .risup 특정 프롬프트 블록 ID·파일명·이름 필터
        #[arg(long)]
        prompt_id: Option<String>,
        /// 유저 페르소나 프롬프트
        #[arg(long)]
        persona: Option<String>,
        /// 작가 노트 프롬프트
        #[arg(long)]
        author_note: Option<String>,
        /// 로어북 스캔 대화 깊이 (기본 10)
        #[arg(long)]
        scan_depth: Option<usize>,
        /// 로어북 재귀 스캔 활성화 (기본 비활성화)
        #[arg(long, conflicts_with = "no_recursion")]
        recursion: bool,
        /// 로어북 재귀 스캔 비활성화 (기본값, 하위 호환용)
        #[arg(long)]
        no_recursion: bool,
        /// 결정적 난수·주사위·로어북 확률용 시드 (지정 시 시각은 2000-01-01 UTC로 고정)
        #[arg(long)]
        seed: Option<u64>,
        /// Lua LLM/axLLM/simpleLLM 호출 시 반환할 오프라인 모의 응답 문자열
        #[arg(long)]
        llm_mock: Option<String>,
        /// 선택된 첫 메시지 인덱스 (-1 또는 생략: first_mes, 0 이상: alternate_greetings[index])
        #[arg(long, allow_hyphen_values = true)]
        greeting_index: Option<i64>,
        /// 선행 멀티턴 히스토리 (ROLE:TEXT, 반복 지정 가능, 예: user:안녕)
        #[arg(long = "history", value_name = "ROLE:TEXT")]
        history: Vec<String>,
        /// Lua 트리거 이벤트 오버라이드
        #[arg(long, value_enum)]
        lua_event: Option<CliLuaEvent>,
        /// 샌드박스 Lua 트리거 실행 비활성화
        #[arg(long)]
        no_lua: bool,
        /// 결과를 JSON 형식으로 출력
        #[arg(long)]
        json: bool,
    },
    /// `.uifumi/tests/*.yaml` 멀티턴 시나리오 테스트 스위트를 실행합니다. 실패 또는 스위트 누락 시 종료 코드 1을 반환합니다.
    Test {
        /// 테스트할 공방 폴더 경로
        workspace_dir: PathBuf,
        /// 특정 스위트 YAML 파일 또는 폴더 경로 (생략 시 `.uifumi/tests/` 자동 탐색)
        #[arg(long)]
        suite: Option<PathBuf>,
        /// 결과를 JSON 형식으로 출력
        #[arg(long)]
        json: bool,
    },
    /// 공방 전체에서 변수명을 일괄 변경합니다.
    RenameVar {
        /// 대상 공방 폴더 경로
        workspace_dir: PathBuf,
        /// 기존 변수명
        old_name: String,
        /// 새 변수명
        new_name: String,
        /// 대상 변수 스코프 (all | chat | temp | toggle)
        #[arg(long, default_value = "all")]
        scope: String,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// 두 아카이브 또는 공방 폴더 간의 구조적 차이를 비교합니다.
    Diff {
        /// 기준(좌측) 아카이브 또는 공방 폴더 경로
        left: PathBuf,
        /// 비교(우측) 아카이브 또는 공방 폴더 경로
        right: PathBuf,
        /// 결과를 JSON 형식으로 출력
        #[arg(long)]
        json: bool,
    },
    /// 공방 내 이미지 에셋을 WebP로 일괄 최적화하고 본문 참조를 갱신합니다.
    OptimizeWebp {
        /// 대상 공방 폴더 경로
        workspace_dir: PathBuf,
        /// 무손실 WebP 모드 사용 (기본은 손실 quality=85)
        #[arg(long)]
        lossless: bool,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// 공방을 Uimori 서재에 등록하거나 동기화합니다. 신규 등록 시 미지원 항목은 결과의 warnings와 unsupported_findings에 표시합니다.
    PushUimori {
        /// 기존 연결을 갱신하지 않고 새 서재 항목으로 등록한 뒤 연결
        #[arg(long, conflicts_with = "watch")]
        create_new: bool,
        /// 푸시할 공방 폴더 경로
        workspace_dir: PathBuf,
        /// Uimori 서버 기본 URL (생략 시 UIMORI_URL / UIMORI_PUBLIC_ORIGIN / http://127.0.0.1:4310)
        #[arg(long)]
        url: Option<String>,
        /// 액세스 토큰을 읽을 환경 변수 이름
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
        /// 푸시 후 테스트 채팅방 자동 생성 생략
        #[arg(long)]
        no_chat: bool,
        /// 첫 푸시 후 저장할 때마다 자동 반영 (네이티브·형식 미확인 페르소나는 등록 후 감시 종료)
        #[arg(long)]
        watch: bool,
        /// 에셋 스탯 캐시를 무시하고 전체 SHA-256 재계산
        #[arg(long)]
        force_rehash: bool,
        /// 로컬 assets/를 건너뛰고 원격 서재의 기존 에셋을 그대로 유지한 채 코드·텍스트만 인플레이스 반영
        #[arg(long, conflicts_with = "create_new")]
        keep_remote_assets: bool,
        /// 로컬 assets/가 비어 있을 때 원격 에셋을 모두 비우고 인플레이스 반영
        #[arg(long, conflicts_with_all = ["create_new", "keep_remote_assets"])]
        allow_empty_assets: bool,
        /// 기존 서재 연결 대신 지정한 리소스 ID에 직접 인플레이스 반영 후 연결
        #[arg(long, value_name = "ID", conflicts_with = "create_new")]
        target_id: Option<String>,
        /// 선택적 리비전 충돌 검사 (생략 시 최신 서재 리비전 위로 즉시 인플레이스 반영)
        #[arg(long, value_name = "REV", conflicts_with_all = ["create_new", "watch"])]
        expected_revision: Option<i64>,
        /// 신규 등록 종류 (bot, persona, module). persona는 캐릭터 카드를 페르소나 역할로 등록합니다. 원본 공방을 보관하세요. persona_sync가 risu일 때만 계속 동기화할 수 있습니다.
        #[arg(long, value_name = "KIND")]
        kind: Option<String>,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// Uimori 서재의 콘텐츠 및 프리셋 목록을 조회합니다.
    ListUimori {
        /// Uimori 서버 기본 URL (생략 시 UIMORI_URL / UIMORI_PUBLIC_ORIGIN / http://127.0.0.1:4310)
        #[arg(long)]
        url: Option<String>,
        /// 액세스 토큰을 읽을 환경 변수 이름
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
        /// 제목·ID·부제목 부분 일치 검색어
        #[arg(long)]
        query: Option<String>,
        /// 리소스 종류 필터 (content | prompt-preset)
        #[arg(long, value_enum)]
        kind: Option<CliUimoriKind>,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// Uimori 서재에서 항목을 내려받아 평문 공방 폴더로 해체합니다.
    PullUimori {
        /// 기존 공방을 같은 상위 폴더에 백업하고 새 공방으로 교체
        #[arg(long)]
        overwrite: bool,
        /// 해체 결과를 저장할 공방 폴더 경로 (-o/--output으로도 지정 가능)
        target_dir: Option<PathBuf>,
        /// 해체 결과를 저장할 공방 폴더 경로 별칭
        #[arg(short = 'o', long = "output", value_name = "DIR")]
        output: Option<PathBuf>,
        /// Uimori 리소스 ID
        #[arg(long)]
        id: String,
        /// Uimori 리소스 종류 (생략 시 content→prompt-preset 자동 판별)
        #[arg(long, value_enum)]
        kind: Option<CliUimoriKind>,
        /// Uimori 서버 기본 URL (생략 시 UIMORI_URL / UIMORI_PUBLIC_ORIGIN / http://127.0.0.1:4310)
        #[arg(long)]
        url: Option<String>,
        /// 액세스 토큰을 읽을 환경 변수 이름
        #[arg(long, default_value = "UIMORI_ACCESS_TOKEN")]
        token_env: String,
        #[arg(long, hide = true)]
        json: bool,
    },
    /// 6개 도메인 도구를 제공하는 MCP stdio 서버를 실행합니다.
    Mcp,
    /// 웹 스튜디오 개발용 로컬 루프백 HTTP 브리지를 실행합니다.
    Serve {
        /// 바인딩할 루프백 포트 번호
        #[arg(long, default_value_t = 4320)]
        port: u16,
    },
}

macro_rules! print_json {
    ($val:expr) => {
        serde_json::to_string_pretty($val)
            .map(|serialized| println!("{serialized}"))
            .map_err(|e| e.to_string())
    };
}

fn parse_history_entries(raw: &[String]) -> Result<Vec<SimChatMessage>, String> {
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let Some((role, content)) = item.split_once(':') else {
            return Err(format!(
                "--history 인자 형식이 올바르지 않습니다 (ROLE:TEXT 필요, 예: user:안녕): {item}"
            ));
        };
        let r = role.trim();
        if r.is_empty() {
            return Err(format!("--history 인자의 역할이 비어 있습니다: {item}"));
        }
        out.push(SimChatMessage {
            role: r.to_string(),
            content: content.to_string(),
            ..Default::default()
        });
    }
    Ok(out)
}

fn parse_kv_pairs(raw: &[String], flag: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for item in raw {
        let Some((k, v)) = item.split_once('=') else {
            return Err(format!(
                "{flag} 인자 형식이 올바르지 않습니다 (KEY=VAL 필요): {item}"
            ));
        };
        let key = k.trim();
        if key.is_empty() {
            return Err(format!("{flag} 인자의 키가 비어 있습니다: {item}"));
        }
        map.insert(key.to_string(), v.to_string());
    }
    Ok(map)
}

fn collect_doctor_targets(raw_targets: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in raw_targets {
        if p.is_dir() {
            if p.join("uifumi.yaml").exists() {
                out.push(p.clone());
            } else {
                if let Ok(entries) = fs::read_dir(p) {
                    for entry in entries.filter_map(|e| e.ok()) {
                        let child = entry.path();
                        if child.is_file() {
                            let ext = child
                                .extension()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if matches!(ext.as_str(), "charx" | "risum" | "risup" | "png" | "json")
                            {
                                out.push(child);
                            }
                        }
                    }
                }
                if let Ok(discovered) = discover_workspaces(p) {
                    out.extend(discovered);
                }
            }
        } else {
            out.push(p.clone());
        }
    }
    out
}

fn is_watch_ignored_path(root: &Path, path: &Path) -> bool {
    normalize_rel(root, path).is_none()
}

fn run_watch_push_uimori(workspace_dir: &Path, req: &UimoriPushRequest) -> Result<(), String> {
    let initial = push_to_uimori(workspace_dir, req).map_err(|e| e.to_string())?;
    if let Ok(line) = serde_json::to_string(&initial) {
        println!("{line}");
    }
    if matches!(initial.persona_sync, Some(PersonaSync::Native | PersonaSync::Unknown)) {
        eprintln!("페르소나 등록은 완료됐지만 자동 동기화를 시작하지 않았습니다. 결과의 warnings를 확인하세요.");
        return Ok(());
    }

    let root = canonical_or_raw(workspace_dir);
    let (tx, rx) = mpsc::channel::<()>();
    let root_cb = root.clone();
    let mut watcher = RecommendedWatcher::new(
        move |res: notify::Result<notify::Event>| {
            let Ok(event) = res else { return };
            if matches!(
                event.kind,
                EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
            ) && event
                .paths
                .iter()
                .any(|p| !is_watch_ignored_path(&root_cb, p))
            {
                let _ = tx.send(());
            }
        },
        notify::Config::default(),
    )
    .map_err(|e| format!("폴더 감시 시작 실패: {e}"))?;

    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|e| format!("폴더 감시 등록 실패: {e}"))?;

    eprintln!(
        "실시간 감시 시작: {} -> {} (종료하려면 Ctrl+C)",
        workspace_dir.display(),
        req.base_url
    );

    let follow_req = UimoriPushRequest {
        base_url: req.base_url.clone(),
        access_token: req.access_token.clone(),
        create_chat: false,
        create_new: false,
        force_rehash: req.force_rehash,
        keep_remote_assets: req.keep_remote_assets,
        allow_empty_assets: req.allow_empty_assets,
        content_kind: req.content_kind.clone(),
        target_id: None,
        expected_revision: None,
    };

    loop {
        if rx.recv().is_err() {
            break;
        }
        loop {
            match rx.recv_timeout(Duration::from_millis(300)) {
                Ok(()) => continue,
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        }
        match push_to_uimori(workspace_dir, &follow_req) {
            Ok(out) => {
                if let Ok(line) = serde_json::to_string(&out) {
                    println!("{line}");
                }
            }
            Err(err) => {
                eprintln!("[경고] 동기화 실패 (감시 유지): {err}");
            }
        }
    }
    Ok(())
}

fn write_workspace(req: UnpackOpRequest) -> Result<(), String> {
    let result = execute_unpack_op(req)?;
    print_json!(&result)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let res: Result<(), String> = match cli.command {
        Commands::Unpack {
            input,
            target_dir,
            verify,
            overwrite,
            ..
        } => write_workspace(UnpackOpRequest {
            action: "unpack".into(),
            source_path: Some(input.to_string_lossy().into_owned()),
            target_dir: Some(target_dir.to_string_lossy().into_owned()),
            verify,
            overwrite,
            ..Default::default()
        }),
        Commands::Pack {
            workspace_dir,
            output,
            ..
        } => pack_from_dir(&workspace_dir, &output)
            .map_err(|e| e.to_string())
            .and_then(|report| print_json!(&report)),
        Commands::Init {
            workspace_dir,
            kind,
            name,
            overwrite,
            ..
        } => write_workspace(UnpackOpRequest {
            action: "init".into(),
            target_dir: Some(workspace_dir.to_string_lossy().into_owned()),
            kind: Some(kind.as_str().into()),
            name: Some(name),
            overwrite,
            ..Default::default()
        }),
        Commands::Diagnose { targets, json } => {
            if targets.len() == 1 && targets[0].join("uifumi.yaml").is_file() {
                diagnose_workspace(&targets[0])
                    .map_err(|e| e.to_string())
                    .and_then(|report| {
                        if json {
                            print_json!(&report)?;
                        } else {
                            println!(
                                "진단 완료: 오류 {}건, 경고 {}건",
                                report.error_count, report.warning_count
                            );
                            for f in &report.findings {
                                println!(
                                    "  [{:?}] {}:{}:{} ({}) {}",
                                    f.severity, f.file, f.line, f.column, f.code, f.message
                                );
                            }
                        }
                        if report.error_count > 0 {
                            Err(format!(
                                "진단 오류 {}건이 발견되었습니다.",
                                report.error_count
                            ))
                        } else {
                            Ok(())
                        }
                    })
            } else {
                let mut dirs = Vec::new();
                for t in &targets {
                    if t.join("uifumi.yaml").is_file() {
                        dirs.push(t.clone());
                    } else {
                        match discover_workspaces(t) {
                            Ok(found) if !found.is_empty() => dirs.extend(found),
                            _ => dirs.push(t.clone()),
                        }
                    }
                }
                let results = diagnose_workspaces_parallel(&dirs);
                let mut total_errors = 0usize;
                let mut json_items = Vec::with_capacity(results.len());
                for (dir, r) in results {
                    match r {
                        Ok(rep) => {
                            total_errors += rep.error_count;
                            if json {
                                json_items.push(json!({
                                    "workspace_dir": dir.display().to_string(),
                                    "ok": rep.ok,
                                    "error_count": rep.error_count,
                                    "warning_count": rep.warning_count,
                                    "findings": rep.findings,
                                }));
                            } else {
                                println!(
                                    "[{}] {} (오류 {}건, 경고 {}건)",
                                    if rep.ok { "PASS" } else { "FAIL" },
                                    dir.display(),
                                    rep.error_count,
                                    rep.warning_count
                                );
                                for f in &rep.findings {
                                    println!(
                                        "  [{:?}] {}:{}:{} ({}) {}",
                                        f.severity, f.file, f.line, f.column, f.code, f.message
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            total_errors += 1;
                            if json {
                                json_items.push(json!({
                                    "workspace_dir": dir.display().to_string(),
                                    "ok": false,
                                    "error": err.to_string(),
                                }));
                            } else {
                                eprintln!("[ERROR] {}: {err}", dir.display());
                            }
                        }
                    }
                }
                if json {
                    if let Err(e) = print_json!(&json_items) {
                        eprintln!("오류: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                if total_errors > 0 {
                    Err(format!("일괄 진단에서 총 {total_errors}건의 오류가 발견되었습니다."))
                } else {
                    Ok(())
                }
            }
        }
        Commands::Doctor { targets, json } => {
            let expanded = collect_doctor_targets(&targets);
            if expanded.is_empty() {
                Err("검증할 아카이브 또는 공방 폴더를 지정해 주세요.".into())
            } else {
                let mut json_reports: Vec<Value> = Vec::new();
                let mut any_failed = false;
                for (p, r) in verify_targets_roundtrip_parallel(&expanded) {
                    match r {
                        Ok(rep) => {
                            if !rep.ok {
                                any_failed = true;
                            }
                            if json {
                                match serde_json::to_value(&rep) {
                                    Ok(v) => json_reports.push(v),
                                    Err(e) => return {
                                        eprintln!("오류: {e}");
                                        ExitCode::FAILURE
                                    },
                                }
                            } else {
                                print!("{}", format_roundtrip_report_text(&rep));
                            }
                        }
                        Err(err) => {
                            any_failed = true;
                            if json {
                                json_reports.push(json!({
                                    "ok": false,
                                    "source_label": p.display().to_string(),
                                    "error": err.to_string(),
                                }));
                            } else {
                                eprintln!("[ERROR] {}: {err}", p.display());
                            }
                        }
                    }
                }
                if json {
                    if let Err(e) = print_json!(&json_reports) {
                        eprintln!("오류: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                if any_failed {
                    Err("일부 대상에서 무손실 왕복 드리프트 또는 오류가 발견되었습니다.".into())
                } else {
                    Ok(())
                }
            }
        }
        Commands::Audit {
            targets,
            uimori_id,
            kind,
            all_uimori,
            url,
            token_env,
            message,
            no_lua,
            only_issues,
            json,
        } => {
            let req = uifumi_core::ops::DiagnoseOpRequest {
                action: "audit".into(),
                targets: targets
                    .iter()
                    .map(|p| p.to_string_lossy().to_string())
                    .collect(),
                uimori_id,
                resource_kind: kind.map(|k| k.as_str().to_string()),
                all_uimori,
                base_url: url,
                token_env: Some(token_env),
                message: Some(message),
                run_lua: !no_lua,
                only_issues,
                ..Default::default()
            };
            execute_diagnose_op(req)
            .and_then(|val| {
                if json {
                    print_json!(&val)?;
                } else {
                    let total = val["total"].as_u64().unwrap_or(0);
                    let passed = val["passed"].as_u64().unwrap_or(0);
                    let failed = val["failed"].as_u64().unwrap_or(0);
                    println!("통합 감사 완료: 총 {total}건 (통과 {passed}, 실패 {failed})");
                    if let Some(items) = val["items"].as_array() {
                        for it in items {
                            let status = if it["ok"].as_bool() == Some(true) {
                                "PASS"
                            } else {
                                "FAIL"
                            };
                            let label = it["label"].as_str().unwrap_or("-");
                            let drifts = it["drift_count"].as_u64().unwrap_or(0);
                            let errs = it["error_count"].as_u64().unwrap_or(0);
                            let warns = it["warning_count"].as_u64().unwrap_or(0);
                            let lore = it["active_lore_count"].as_u64().unwrap_or(0);
                            let blks = it["prompt_block_count"].as_u64().unwrap_or(0);
                            let msgs = it["compiled_message_count"].as_u64().unwrap_or(0);
                            let unexp = it["unexpanded_cbs"]
                                .as_array()
                                .map(|a| a.len())
                                .unwrap_or(0);
                            println!(
                                "  [{status}] {label} | drifts={drifts} err={errs} warn={warns} lore={lore} blocks={blks} msgs={msgs} unexp={unexp}"
                            );
                            if let Some(le) = it["lua_error"].as_str() {
                                println!("    lua_error: {le}");
                            }
                            if let Some(pe) = it["pull_error"].as_str() {
                                println!("    pull_error: {pe}");
                            }
                        }
                    }
                }
                if val["ok"].as_bool() == Some(true) {
                    Ok(())
                } else {
                    Err(format!(
                        "통합 감사 실패 ({}건 실패)",
                        val["failed"].as_u64().unwrap_or(1)
                    ))
                }
            })
        }
        Commands::Simulate {
            cases_stdin,
            workspace_dir,
            message,
            mode,
            user_name,
            vars,
            toggles,
            input,
            prompt_id,
            persona,
            author_note,
            scan_depth,
            recursion,
            no_recursion,
            seed,
            llm_mock,
            greeting_index,
            history,
            lua_event,
            no_lua,
            json,
        } => parse_kv_pairs(&vars, "--var")
            .and_then(|variables| {
                let parsed_toggles = parse_kv_pairs(&toggles, "--toggle")?;
                let chat_history = parse_history_entries(&history)?;
                Ok((variables, parsed_toggles, chat_history))
            })
            .and_then(|(variables, toggles, chat_history)| {
                let req = SimulateRequest {
                    message,
                    mode: mode.as_str().into(),
                    user_name,
                    variables,
                    toggles,
                    input_text: input,
                    prompt_id,
                    run_lua: !no_lua,
                    lua_event: lua_event.map(|ev| ev.as_str().into()),
                    chat_history,
                    persona_prompt: persona,
                    author_note,
                    scan_depth,
                    enable_recursion: recursion && !no_recursion,
                    seed,
                    llm_mock,
                    greeting_index,
                };
                if cases_stdin {
                    let cases: Vec<uifumi_core::simulate::SimulateCaseOverride> =
                        serde_json::from_reader(std::io::BufReader::new(std::io::stdin().lock()))
                            .map_err(|e| format!("--cases-stdin JSON 배열 처리 오류: {e}"))?;
                    if cases.is_empty() {
                        return Err("--cases-stdin에 시뮬레이션 사례가 필요합니다.".into());
                    }
                    let batch = uifumi_core::simulate::simulate_workspace_batch(&workspace_dir, &req, &cases)
                        .map_err(|e| e.to_string())?;
                    let mut output = Vec::with_capacity(batch.len());
                    for (label, result) in batch {
                        let mut row = serde_json::to_value(result).map_err(|e| e.to_string())?;
                        row["label"] = json!(label);
                        output.push(row);
                    }
                    return serde_json::to_writer(std::io::stdout().lock(), &output).map_err(|e| e.to_string());
                }
                let out = simulate_workspace(&workspace_dir, &req).map_err(|e| e.to_string())?;
                if json {
                    print_json!(&out)
                } else {
                    println!(
                        "활성 로어 {}건 / 추정 토큰 {}",
                        out.active_lore.len(),
                        out.estimated_tokens
                    );
                    if let Some(ref err) = out.lua_error {
                        println!("[Lua 오류] {err}");
                    }
                    for line in &out.lua_logs {
                        println!("[Lua] {line}");
                    }
                    println!("{}", out.after_regex);
                    Ok(())
                }
            }),
        Commands::Test {
            workspace_dir,
            suite,
            json,
        } => match run_workspace_tests(&workspace_dir, suite.as_deref(), None) {
            Ok(report) => {
                if json {
                    if let Err(e) = print_json!(&report) {
                        eprintln!("오류: {e}");
                        return ExitCode::FAILURE;
                    }
                } else {
                    println!("{}", format_test_report_text(&report));
                }
                if report.ok && report.scenario_count > 0 {
                    Ok(())
                } else if report.scenario_count == 0 {
                    Err("실행할 시나리오 테스트(.uifumi/tests/*.yaml)를 찾지 못했습니다.".into())
                } else {
                    Err(format!(
                        "시나리오 테스트 실패 ({}/{} 실패)",
                        report.failed_scenarios, report.scenario_count
                    ))
                }
            }
            Err(err) => Err(err.to_string()),
        },
        Commands::RenameVar {
            workspace_dir,
            old_name,
            new_name,
            scope,
            ..
        } => RenameScope::from_str_opt(Some(&scope))
            .and_then(|parsed_scope| {
                rename_workspace_variable_scoped(&workspace_dir, &old_name, &new_name, parsed_scope)
            })
            .map_err(|e| e.to_string())
            .and_then(|report| {
                if !report.updated_files.is_empty() {
                    uifumi_core::store::notify_studio_workspace_changed(
                        &workspace_dir,
                        &report.updated_files,
                    );
                }
                print_json!(&report)
            }),
        Commands::Diff { left, right, json } => diff_targets(&left, &right)
            .map_err(|e| e.to_string())
            .and_then(|report| {
                if json {
                    print_json!(&report)
                } else {
                    println!("{}", format_diff_report_text(&report));
                    Ok(())
                }
            }),
        Commands::OptimizeWebp {
            workspace_dir,
            lossless,
            ..
        } => optimize_assets_webp_with_options(&workspace_dir, lossless)
            .map_err(|e| e.to_string())
            .and_then(|report| {
                let mut touched = report.updated_files.clone();
                for (o, n) in &report.renamed_paths {
                    touched.push(o.clone());
                    touched.push(n.clone());
                }
                if !touched.is_empty() {
                    uifumi_core::store::notify_studio_workspace_changed(&workspace_dir, &touched);
                }
                print_json!(&report)
            }),
        Commands::PushUimori {
            create_new,
            workspace_dir,
            url,
            token_env,
            no_chat,
            watch,
            force_rehash,
            keep_remote_assets,
            allow_empty_assets,
            target_id,
            expected_revision,
            kind,
            ..
        } => {
            let base_url = resolve_uimori_url(url.as_deref());
            let token = resolve_uimori_token(None, Some(&token_env));
            let req = UimoriPushRequest {
                base_url,
                access_token: token,
                create_chat: !no_chat,
                create_new,
                force_rehash,
                keep_remote_assets,
                allow_empty_assets,
                content_kind: kind,
                target_id,
                expected_revision,
            };
            if create_new {
                push_to_uimori_as_new(&workspace_dir, &req)
                    .map_err(|e| e.to_string())
                    .and_then(|out| print_json!(&out))
            } else if watch {
                run_watch_push_uimori(&workspace_dir, &req)
            } else {
                push_to_uimori(&workspace_dir, &req)
                    .map_err(|e| e.to_string())
                    .and_then(|out| print_json!(&out))
            }
        }
        Commands::ListUimori {
            url,
            token_env,
            query,
            kind,
            ..
        } => {
            let base_url = resolve_uimori_url(url.as_deref());
            let token = resolve_uimori_token(None, Some(&token_env));
            list_uimori_library(&base_url, token.as_deref())
                .map_err(|e| e.to_string())
                .and_then(|mut items| {
                    if let Some(k) = kind {
                        items.retain(|i| i.resource_kind.eq_ignore_ascii_case(k.as_str()));
                    }
                    if let Some(q) = query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        let needle = q.to_ascii_lowercase();
                        items.retain(|i| {
                            i.title.to_ascii_lowercase().contains(&needle)
                                || i.id.to_ascii_lowercase().contains(&needle)
                                || i.subtitle.to_ascii_lowercase().contains(&needle)
                        });
                    }
                    print_json!(&items)
                })
        }
        Commands::PullUimori {
            overwrite,
            target_dir,
            output,
            id,
            kind,
            url,
            token_env,
            ..
        } => {
            let resolved_dir = target_dir.or(output).ok_or_else(|| {
                "해체 결과를 저장할 공방 폴더 경로(<TARGET_DIR> 또는 -o/--output)를 지정해 주세요."
                    .to_string()
            });
            resolved_dir.and_then(|dst| {
                write_workspace(UnpackOpRequest {
                    action: "uimori_pull".into(),
                    target_dir: Some(dst.to_string_lossy().into_owned()),
                    resource_kind: kind.map(|k| k.as_str().into()),
                    target_id: Some(id),
                    base_url: url,
                    token_env: Some(token_env),
                    overwrite,
                    ..Default::default()
                })
            })
        }
        Commands::Mcp => mcp::run_stdio_server().map_err(|e| e.to_string()),
        Commands::Serve { port } => serve::run_http_bridge(port).map_err(|e| e.to_string()),
    };

    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("오류: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_kv_pairs_accepts_equals_in_value_and_rejects_malformed() {
        let parsed = parse_kv_pairs(
            &["hp=100".into(), "expr=a=b".into()],
            "--var",
        )
        .unwrap();
        assert_eq!(parsed.get("hp").map(String::as_str), Some("100"));
        assert_eq!(parsed.get("expr").map(String::as_str), Some("a=b"));

        assert!(parse_kv_pairs(&["missing_eq".into()], "--var").is_err());
        assert!(parse_kv_pairs(&["=empty_key".into()], "--var").is_err());
    }

    #[test]
    fn cli_parses_typed_enums_and_simulate_overrides() {
        let parsed = Cli::try_parse_from([
            "uifumi",
            "simulate",
            "./ws",
            "--mode",
            "editoutput",
            "--lua-event",
            "display",
            "--user-name",
            "Alice",
            "--var",
            "hp=50",
            "--var",
            "mp=20",
            "--toggle",
            "nsfw=1",
            "--input",
            "hello",
        ])
        .unwrap();

        match parsed.command {
            Commands::Simulate {
                mode,
                user_name,
                vars,
                toggles,
                input,
                lua_event,
                ..
            } => {
                assert_eq!(mode.as_str(), "editoutput");
                assert_eq!(user_name, "Alice");
                assert_eq!(vars.len(), 2);
                assert_eq!(toggles, vec!["nsfw=1"]);
                assert_eq!(input.as_deref(), Some("hello"));
                assert_eq!(lua_event.map(|e| e.as_str()), Some("display"));
            }
            _ => panic!("expected simulate command"),
        }

        assert!(Cli::try_parse_from(["uifumi", "init", "./ws", "--kind", "invalid"]).is_err());

        let watch_cmd = Cli::try_parse_from([
            "uifumi",
            "push-uimori",
            "./ws",
            "--url",
            "http://127.0.0.1:4310",
            "--watch",
            "--no-chat",
            "--keep-remote-assets",
        ])
        .unwrap();
        match watch_cmd.command {
            Commands::PushUimori {
                watch,
                no_chat,
                keep_remote_assets,
                ..
            } => {
                assert!(watch);
                assert!(no_chat);
                assert!(keep_remote_assets);
            }
            _ => panic!("expected push-uimori command"),
        }
        assert!(Cli::try_parse_from([
            "uifumi",
            "push-uimori",
            "./ws",
            "--create-new",
            "--keep-remote-assets",
        ])
        .is_err());
        assert!(is_watch_ignored_path(Path::new("ws"), Path::new("ws/.uifumi/uimori-link.json")));
        assert!(is_watch_ignored_path(Path::new("ws"), Path::new("ws/.git/HEAD")));
        assert!(!is_watch_ignored_path(Path::new("ws"), Path::new("ws/lorebook/test.md")));

        let test_cmd = Cli::try_parse_from([
            "uifumi",
            "test",
            "./ws",
            "--suite",
            "smoke.yaml",
            "--json",
        ])
        .unwrap();
        match test_cmd.command {
            Commands::Test {
                workspace_dir,
                suite,
                json,
            } => {
                assert_eq!(workspace_dir, PathBuf::from("./ws"));
                assert_eq!(suite, Some(PathBuf::from("smoke.yaml")));
                assert!(json);
            }
            _ => panic!("expected test command"),
        }

        let sim_full = Cli::try_parse_from([
            "uifumi",
            "simulate",
            "./ws",
            "--persona",
            "Traveler",
            "--author-note",
            "Keep tense",
            "--scan-depth",
            "4",
            "--no-recursion",
            "--seed",
            "42",
            "--prompt-id",
            "p_core",
            "--history",
            "user:Hi",
            "--history",
            "assistant:Welcome",
        ])
        .unwrap();
        match sim_full.command {
            Commands::Simulate {
                persona,
                author_note,
                scan_depth,
                recursion,
                no_recursion,
                seed,
                prompt_id,
                history,
                ..
            } => {
                assert_eq!(persona.as_deref(), Some("Traveler"));
                assert_eq!(author_note.as_deref(), Some("Keep tense"));
                assert_eq!(scan_depth, Some(4));
                assert!(!recursion);
                assert!(no_recursion);
                assert_eq!(seed, Some(42));
                assert_eq!(prompt_id.as_deref(), Some("p_core"));
                let parsed_hist = parse_history_entries(&history).unwrap();
                assert_eq!(parsed_hist.len(), 2);
                assert_eq!(parsed_hist[0].role, "user");
                assert_eq!(parsed_hist[1].content, "Welcome");
            }
            _ => panic!("expected simulate command"),
        }

        let sim_default = Cli::try_parse_from(["uifumi", "simulate", "./ws"]).unwrap();
        match sim_default.command {
            Commands::Simulate {
                recursion,
                no_recursion,
                ..
            } => {
                assert!(!recursion);
                assert!(!no_recursion);
            }
            _ => panic!("expected simulate command"),
        }

        let sim_rec = Cli::try_parse_from(["uifumi", "simulate", "./ws", "--recursion"]).unwrap();
        match sim_rec.command {
            Commands::Simulate {
                recursion,
                no_recursion,
                ..
            } => {
                assert!(recursion);
                assert!(!no_recursion);
            }
            _ => panic!("expected simulate command"),
        }

        assert!(
            Cli::try_parse_from(["uifumi", "simulate", "./ws", "--recursion", "--no-recursion"])
                .is_err()
        );

        let pull_alias = Cli::try_parse_from([
            "uifumi",
            "pull-uimori",
            "--kind",
            "prompt-preset",
            "--id",
            "abc",
            "-o",
            "./out",
            "--json",
        ])
        .unwrap();
        match pull_alias.command {
            Commands::PullUimori {
                target_dir,
                output,
                id,
                ..
            } => {
                assert!(target_dir.is_none());
                assert_eq!(output, Some(PathBuf::from("./out")));
                assert_eq!(id, "abc");
            }
            _ => panic!("expected pull-uimori command"),
        }

        assert!(Cli::try_parse_from(["uifumi", "list-uimori", "--json"]).is_ok());

        let audit_cmd = Cli::try_parse_from([
            "uifumi",
            "audit",
            "--uimori-id",
            "fa0fe61b",
            "--kind",
            "prompt-preset",
            "--only-issues",
            "--json",
        ])
        .unwrap();
        match audit_cmd.command {
            Commands::Audit {
                uimori_id,
                kind,
                only_issues,
                json,
                ..
            } => {
                assert_eq!(uimori_id.as_deref(), Some("fa0fe61b"));
                assert_eq!(kind.map(|k| k.as_str()), Some("prompt-preset"));
                assert!(only_issues);
                assert!(json);
            }
            _ => panic!("expected audit command"),
        }

        let sim_v063 = Cli::try_parse_from([
            "uifumi",
            "simulate",
            "./ws",
            "--mode",
            "edittrans",
            "--llm-mock",
            "mocked",
        ])
        .unwrap();
        match sim_v063.command {
            Commands::Simulate { mode, llm_mock, .. } => {
                assert_eq!(mode.as_str(), "edittrans");
                assert_eq!(llm_mock.as_deref(), Some("mocked"));
            }
            _ => panic!("expected simulate command"),
        }

        let list_filtered = Cli::try_parse_from([
            "uifumi",
            "list-uimori",
            "--query",
            "hero",
            "--kind",
            "content",
            "--json",
        ])
        .unwrap();
        match list_filtered.command {
            Commands::ListUimori { query, kind, .. } => {
                assert_eq!(query.as_deref(), Some("hero"));
                assert_eq!(kind.map(|k| k.as_str()), Some("content"));
            }
            _ => panic!("expected list-uimori command"),
        }

        let pull_auto =
            Cli::try_parse_from(["uifumi", "pull-uimori", "--id", "preset_1", "-o", "./out"])
                .unwrap();
        match pull_auto.command {
            Commands::PullUimori { kind, id, .. } => {
                assert!(kind.is_none());
                assert_eq!(id, "preset_1");
            }
            _ => panic!("expected pull-uimori command"),
        }
    }
}
