# Uifumi (우이후미)

RisuAI 캐릭터 카드(`.charx`), 모듈(`.risum`), 프롬프트 프리셋(`.risup`)을 평문 폴더로 무손실 해체(Unpack)해 사람과 AI 에이전트가 함께 다듬고 다시 원본 규격으로 제본(Pack)하는 Windows 네이티브 창작 공방입니다.

## 주요 구성

- **`crates/uifumi-core`**: RPack, `.charx`(ZIP + CCv3↔Risu 로어북 동기화), `.risum`, `.risup`(AES-256-GCM + MsgPack + Gzip/Zlib/Raw), Unpacked 폴더 엔진, CBS·Lua(`full_moon`)·정규식·에셋 정적 진단기, 결정론적 시뮬레이터, WebP 최적화·출력식 마법사, 오프라인 Danbooru 태그 사전.
- **`crates/uifumi-cli` (`uifumi.exe`)**: 터미널 CLI, 6개 도구 MCP stdio 서버(`uifumi mcp`), 로컬 개발 브리지(`uifumi serve`).
- **`src-tauri` (`uifumi-studio.exe`) + `web/`**: Tauri v2(Windows 내장 WebView2) + React + CodeMirror 6 기반 고서관 제본 공방 데스크톱 앱과 `notify` 실시간 파일 감시.

## Unpacked 공방 폴더 구조

```text
my-bot/
├── uifumi.yaml              # 작품 이름, 포맷 종류, 버전, 태그, 프리셋 파라미터
├── description.md           # 캐릭터/모듈 설명
├── first-message.md         # 첫 메시지 (.charx)
├── global-note.md           # 글로벌 노트
├── creator-notes.md         # 제작자 코멘트
├── variables.txt            # 기본 변수 (key=value)
├── toggles.txt              # 커스텀 토글 정의
├── greetings/               # 대체 인사말 (001.md, 002.md ...)
├── lorebook/                # 폴더 계층 = OS 하위 폴더, 개별 항목 = YAML 프론트매터 + .md
├── scripts/
│   ├── lua/                 # Lua 섹션별 .lua 파일
│   ├── regex/               # 정규식 규칙별 .yaml 파일
│   └── triggers.json        # 비-Lua 구조화 트리거 (존재 시)
├── styles/background.html   # 배경 HTML 및 CSS
├── assets/                  # 원본 이름과 확장자를 보존한 이미지/미디어 에셋
└── .uifumi/raw.json         # 미지원 확장 필드 및 압축 모드 무손실 보존 스냅샷
```

## CLI 사용법

```powershell
# 아카이브를 평문 공방 폴더로 해체
.\target\release\uifumi.exe unpack .\character.charx .\my-bot

# 공방 정적 진단 (CBS, Lua 문법, 정규식, 누락 에셋, 미정의 변수)
.\target\release\uifumi.exe diagnose .\my-bot

# 로어북 및 정규식 시뮬레이션
.\target\release\uifumi.exe simulate .\my-bot --message "도서관에 들어갔다" --mode editdisplay

# 평문 공방 폴더를 다시 아카이브로 제본
.\target\release\uifumi.exe pack .\my-bot .\character-out.charx
```

## MCP 서버 등록 (Antigravity / Claude Code / Codex)

```json
{
  "mcpServers": {
    "uifumi": {
      "command": "D:\\Tools\\uifumi\\uifumi.exe",
      "args": ["mcp"]
    }
  }
}
```

제공 도구(6개): `risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_simulate`, `risu_assets`, `danbooru_tag`.

## 데스크톱 앱 개발 및 빌드

```powershell
# 프론트엔드 정적 검사 및 빌드
npm.cmd run check
npm.cmd run build:web

# Rust 전체 테스트 및 네이티브 릴리스 바이너리 빌드
cargo test --workspace
cargo build --workspace --release
```
