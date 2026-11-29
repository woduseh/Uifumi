# Uifumi (우이후미)

RisuAI 캐릭터 카드(`.charx`), 모듈(`.risum`), 프롬프트 프리셋(`.risup`)을 평문 폴더로 무손실 해체(Unpack)해 사람과 AI 에이전트가 함께 다듬고 다시 원본 규격으로 제본(Pack)하거나 Uimori 서재와 실시간 동기화하는 Windows 네이티브 창작 공방입니다.

## 주요 구성

- **`crates/uifumi-core`**: RPack, `.charx`(ZIP + CCv3↔Risu 로어북 완전 동기화), `.risum`, `.risup`(AES-256-GCM + MsgPack + Gzip/Zlib/Raw), Unpacked v2 폴더 엔진(모듈화 `workspace/*`, 불변 슬러그 파일명, `_order.yaml`, 다중 Lua 트리거 1급 파일화, Residual Overlay v2), 통합 RPC 세션(`StudioSession`), 무손실 왕복 오라클(`doctor`), 단일 CBS CST·Lua AST(`full_moon`)·정규식·에셋 정적 진단기 및 심볼 리팩터링, 4단계 시뮬레이터(트리거 이벤트·조건·비-Lua 트리거 추적 + 샌드박스 Lua 5.4 `mlua` + 로어북 + 2-Pass CBS + `fancy-regex`), 네이티브 HTTP(`ureq`) 기반 Uimori Pull 및 인플레이스 Live Link, WebP 최적화·출력식 마법사, 오프라인 Danbooru 태그 사전.
- **`crates/uifumi-cli` (`uifumi.exe`)**: 터미널 CLI, 6개 도구 MCP stdio 서버(`uifumi mcp`), 루프백·워크스페이스 스코프 제한 로컬 개발 브리지(`uifumi serve`).
- **`src-tauri` (`uifumi-studio.exe`) + `web/`**: Tauri v2(동적 `assetProtocol` 스코프 + 명시적 CSP + 단일 `rpc_dispatch`) + React + CodeMirror 6 기반 고서관 제본 공방 데스크톱 앱, 격리된 `iframe` 프리뷰, `notify` 실시간 3-way 핫머지.

## Unpacked v2 공방 폴더 구조

파일명에 순번 접두사(`001_`)를 넣지 않고 고정 슬러그와 `_order.yaml`을 분리해, 항목 순서를 바꿔도 기존 파일 경로와 Git 이력, 에이전트 편집 맥락이 유지됩니다.

```text
my-bot/
├── uifumi.yaml              # 포맷 v2 매니페스트, 작품 이름, 버전, 태그, 프리셋 파라미터
├── description.md           # 캐릭터/모듈 설명
├── first-message.md         # 첫 메시지 (.charx)
├── global-note.md           # 글로벌 노트
├── creator-notes.md         # 제작자 코멘트
├── variables.txt            # 기본 변수 (key=value)
├── toggles.txt              # 커스텀 토글 정의
├── greetings/               # 대체 인사말 (.md) + _order.yaml
├── lorebook/                # OS 하위 폴더 = 로어북 폴더, 항목 = YAML 프론트매터 .md + _order.yaml
├── scripts/
│   ├── lua/                 # 다중 Lua 트리거·섹션별 .lua 파일 + _order.yaml (이벤트·LLA·조건)
│   ├── regex/               # 정규식 규칙별 .yaml 파일 + _order.yaml
│   └── triggers.json        # 비-Lua 구조화 트리거 및 슬롯 순서 (존재 시)
├── styles/background.html   # 배경 HTML 및 CSS
├── assets/                  # 원본 이름과 확장자를 보존한 이미지/미디어 에셋
└── .uifumi/
    ├── raw.json             # Residual Overlay v2: 미승격 확장 필드·압축 모드만 보존하는 경량 오버레이
    └── uimori-link.json     # Uimori 서재 연결 ID·리비전·에셋 해시 캐시 (연결 시)
```

## CLI 사용법

```powershell
# 새 평문 공방 폴더 초기화 (charx | risum | risup)
.\target\release\uifumi.exe init .\my-bot --kind charx --name "새 작품"

# 아카이브를 평문 공방 폴더로 해체
.\target\release\uifumi.exe unpack .\character.charx .\my-bot

# 공방 정적 진단 (CBS, Lua 문법, 정규식, 누락 에셋, 미정의 변수)
.\target\release\uifumi.exe diagnose .\my-bot

# 아카이브 또는 공방 무손실 왕복 무결성 검증 (JSON Pointer + 에셋 SHA-256)
.\target\release\uifumi.exe doctor .\character.charx .\my-bot

# 두 아카이브 또는 공방 폴더 간 구조적 차이 비교
.\target\release\uifumi.exe diff .\old.charx .\my-bot

# 샌드박스 Lua + 로어북 + 2-Pass CBS + 정규식 시뮬레이션
.\target\release\uifumi.exe simulate .\my-bot --message "도서관에 들어갔다" --mode editdisplay --var hp=100

# 공방 전체 변수명 일괄 변경 (variables.txt · CBS · Lua 동시 갱신)
.\target\release\uifumi.exe rename-var .\my-bot hp health

# Uimori 서재 목록 조회, 가져오기(Pull), 인플레이스 반영(Push)
.\target\release\uifumi.exe list-uimori --url http://127.0.0.1:4310
.\target\release\uifumi.exe pull-uimori .\my-bot --id <target_id> --kind content
.\target\release\uifumi.exe push-uimori .\my-bot

# 평문 공방 폴더를 다시 아카이브로 제본
.\target\release\uifumi.exe pack .\my-bot .\character-out.charx

# 웹 프론트엔드 로컬 개발용 HTTP 브리지 실행 (기본 포트 4320)
.\target\release\uifumi.exe serve --port 4320
```

## MCP 서버 등록 (Antigravity / Claude Code / Codex)

```json
{
  "mcpServers": {
    "uifumi": {
      "command": "C:\\path\\to\\uifumi.exe",
      "args": ["mcp"]
    }
  }
}
```

제공 도구(6개 고정): `risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_simulate`, `risu_assets`, `danbooru_tag`.

## 데스크톱 앱 개발 및 빌드

```powershell
# 1. 프론트엔드 정적 검사 및 빌드 (네이티브 빌드 전 선행 필수)
npm.cmd run check
npm.cmd run build:web

# 2. Rust 정적 검사, 전체 테스트 및 네이티브 릴리스 바이너리 빌드
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --workspace --release
```
