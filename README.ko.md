# Uifumi (우이후미)

[English](README.md) · **한국어**

RisuAI 캐릭터 카드(`.charx`, PNG, JSON), 모듈(`.risum`), 프롬프트 프리셋(`.risup`)을 평문 폴더로 해체(Unpack)해 사람과 AI 에이전트가 함께 편집하고, 다시 원본 규격으로 무손실 제본(Pack)하거나 Uimori 서재와 실시간 동기화하는 Windows 네이티브 공방·CLI·MCP 도구입니다.

- **평문 폴더 우선(Unpacked-First)**: 마크다운·YAML·Lua·에셋 파일과 고정 슬러그 + `_order.yaml`로 순서를 바꿔도 파일 경로와 Git 이력을 안정적으로 유지합니다.
- **무손실 왕복 보존**: 미승격 확장 필드, `x_meta`, `.risup` 압축 모드를 `.uifumi/raw.json`에 보존해 `unpack → pack` 왕복 드리프트를 막습니다.
- **정적 진단·테스트·시뮬레이션**: 실제 RisuAI 런타임 결함에 집중한 정적 검사(CBS·Lua AST·정규식·DOMPurify 함정·캐릭터 온보딩 HTML/설정·에셋·변수), 온보딩 파일을 포함한 스코프별(`all`/`chat`/`temp`/`toggle`) 변수명 안전 일괄 변경, RisuAI v2026.12·Uimori v1.0 정합 로컬 시뮬레이션, 선언형 멀티턴 YAML 테스트를 지원합니다.
- **Uimori v1.0 실시간 연동 & 6-Tool MCP**: 로컬/원격 HTTPS Uimori 서재와 Pull/인플레이스 Push를 주고받으며, AI 에이전트에 6개 핵심 도메인 도구를 stdio MCP(`2025-06-18`)로 제공합니다.

## Unpacked v2 공방 폴더 구조

```text
my-bot/
├── uifumi.yaml                 # 포맷 v2 매니페스트: 작품 이름, 버전, 태그, 프리셋 파라미터
├── description.md              # 캐릭터/모듈 설명 (.risup은 main-prompt.md)
├── first-message.md            # 첫 메시지 (.charx; .risup은 jailbreak.md)
├── personality.md              # 캐릭터 성격 (.charx, 비어 있지 않을 때만 생성)
├── scenario.md                 # 시나리오 (.charx, 비어 있지 않을 때만 생성)
├── global-note.md              # 글로벌 노트
├── creator-notes.md            # 제작자 코멘트
├── example-message.md          # 대사 예시 (.charx)
├── variables.txt               # 기본 변수 (key=value)
├── toggles.txt                 # 커스텀 토글 정의
├── greetings/                  # 대체 인사말 (.md) + _order.yaml
├── onboarding/                 # 캐릭터 온보딩: config.yaml, index.html, floating-button.html (.charx, 존재 시)
├── lorebook/                   # OS 하위 폴더 = 로어북 폴더, 항목 = YAML 프론트매터 .md + _order.yaml
├── prompts/                    # 프롬프트 템플릿 블록 (.risup) + _order.yaml
├── scripts/
│   ├── lua/                    # Lua 트리거 (.lua) + _order.yaml
│   ├── regex/                  # 정규식 규칙 (.yaml) + _order.yaml
│   └── triggers.json           # 비-Lua 구조화 트리거 및 슬롯 순서 (존재 시)
├── styles/background.html      # 배경 HTML 및 CSS
├── assets/                     # 원본 이름과 확장자를 보존한 이미지/미디어 에셋
└── .uifumi/
    ├── raw.json                # Residual Overlay v2: 미승격 확장 필드·압축 메타데이터 오버레이
    ├── uimori-link.json        # Uimori 서재 연결 ID·리비전·에셋 해시 캐시 (연결 시)
    └── tests/*.yaml            # 선언형 멀티턴 시뮬레이션 테스트 스위트 (존재 시)
```

## CLI 사용법

전체 옵션은 `uifumi.exe --help`로 확인할 수 있습니다.

```powershell
# 새 공방 초기화 또는 아카이브(.charx / .risum / .risup / PNG / JSON) 해체
.\target\release\uifumi.exe init .\my-bot --kind charx --name "새 작품"
.\target\release\uifumi.exe unpack .\character.charx .\imported-bot --verify

# 정적 진단, 무손실 왕복 검증, 원샷 통합 감사, 두 대상 간 구조 비교
.\target\release\uifumi.exe diagnose .\my-bot
.\target\release\uifumi.exe doctor .\character.charx .\my-bot
.\target\release\uifumi.exe audit .\my-bot --only-issues
.\target\release\uifumi.exe diff .\old.charx .\my-bot

# 로컬 시뮬레이션, 멀티턴 YAML 테스트 실행, 전역 변수 리네임, WebP 최적화
.\target\release\uifumi.exe simulate .\my-bot --message "도서관에 들어갔다" --mode editdisplay --var hp=100
.\target\release\uifumi.exe test .\my-bot
.\target\release\uifumi.exe rename-var .\my-bot hp health --scope chat
.\target\release\uifumi.exe optimize-webp .\my-bot

# 로컬/원격 HTTPS Uimori 연동 (기본 UIMORI_ACCESS_TOKEN 사용, --token-env로 변경 가능)
.\target\release\uifumi.exe list-uimori --url http://127.0.0.1:4310
.\target\release\uifumi.exe pull-uimori .\from-library --id <target_id> --url https://your-uimori.example
.\target\release\uifumi.exe push-uimori .\my-bot --watch

# 평문 공방 제본 또는 웹 UI 개발용 루프백 HTTP 브리지 실행
.\target\release\uifumi.exe pack .\my-bot .\character-out.charx
.\target\release\uifumi.exe serve --port 4320
```

### 기존 작품을 보호하는 방법

- Studio에서 저장 응답이 도착하기 전에 이어 쓴 내용은 다음 저장에 반영됩니다. 충돌을 검토한 뒤 같은 파일이 다시 바뀌면 새 디스크 내용을 확인할 때까지 덮어쓰기를 보류합니다.
- `doctor`는 원본에서 추출한 메타데이터와 에셋 해시를 실제 재제본한 아카이브에서 다시 읽은 값과 비교합니다. 큰 작품은 해체한 공방과 재제본 파일이 함께 들어갈 임시 디스크 공간이 필요합니다. `audit`는 원래 공방을 한 번 읽어 왕복 검사·진단·시뮬레이션·테스트에 공유합니다.
- `init`, `unpack`, `pull-uimori`는 비어 있는 폴더나 새 경로를 받습니다. 기존 공방을 의도적으로 교체할 때만 `--overwrite`(MCP의 `overwrite: true`)를 사용하세요. 같은 상위 폴더의 `backup_dir`에 기존 공방 전체가 남습니다. 새 작품에 이전 서재 연결이나 에셋을 물려주지 않습니다.
- 공방에 온보딩이 없으면 서재에만 있는 온보딩을 유지합니다. 공방에서 가져오거나 작성해 동기화한 온보딩은 로컬에서 삭제해 서재에도 반영할 수 있습니다.
- 연결된 공방의 `push-uimori`는 기본적으로 현재 최신 원격 리비전 위에 마찰 없이 곧바로 인플레이스 반영하며(선택적 CAS), 원격 전용 Uimori v1.0 필드(`package.modules` 연결 모듈, `translationGuide`, `appearanceProfiles`, `extensions.uimori`, `extensions.risuai.onboarding`)를 투명 보존하고 변경된 PNG·JPEG·WebP·GIF·AVIF 에셋(개당 최대 90 MiB)만 증분 업로드합니다. 대상이 사라졌거나 형식이 다르면 중단합니다. 원격 에셋이 있는데 로컬 `assets/`가 비어 있으면 유지 또는 전체 삭제를 명시해야 합니다. 엄격한 리비전 충돌 차단이 필요할 때만 `--expected-revision <N>`(MCP `expected_revision`)을 지정하고, 별도 Pull 없이 기존 원격 항목에 바로 연결해 반영할 때는 `--target-id <ID>`(MCP `target_id`/`uimori_id`), 에셋 원본이 없는 환경에서 원격 에셋을 유지할 때는 `--keep-remote-assets`(`keep_remote_assets: true`), 의도적으로 원격 에셋을 모두 비울 때는 `--allow-empty-assets`(`allow_empty_assets: true`), 새 항목으로 별도 등록하고 재연결할 때는 `--create-new`(`create_new: true`), 서재를 변경하지 않고 대상 형식과 반영 계획만 점검할 때는 `risu_pack`의 `dry_run: true`를 사용하세요. `pull-uimori`와 `audit --uimori-id`에서 `--kind`(`resource_kind`)를 생략하면 `content` 조회 후 HTTP 404 시 `prompt-preset`을 자동으로 판별합니다.
- Uimori 네이티브 콘텐츠(`format: "native-work-v1" | "native-persona-v1" | "native-module-v1"`)와 네이티브 프리셋(`programKind: "native-semantic" | "native-translation-v1"`)은 Risu 아카이브(`.charx`/`.risum`/`.risup`)가 아니므로 `list-uimori`·`audit --all-uimori`·Studio 서재 목록에서 자동 제외되며, 명시적인 `pull-uimori`·인플레이스 `push-uimori` 시 대상 형식에 맞는 안내 오류와 함께 안전하게 차단됩니다. 해당 항목은 Uimori 스튜디오 또는 Uimori MCP(`resource_read` / `resource_patch` / `resource_save`)에서 편집하세요.
- `simulate --seed`는 Lua 5.4와 CBS에 재현 가능한 난수를 사용하고 시각을 2000-01-01 00시 UTC로 고정합니다. 우이후미는 연결할 프롬프트 블록이 없는 `@@position pt_*` 로어도 보존하며, 이 그룹은 처음 활성화된 순서로 출력합니다. 시뮬레이터는 RisuAI v2026.12.240 및 Uimori v1.0 런타임 규격을 따릅니다: RapidCBS `panpka` 동작(지연 `#when`, `#func`/`call::`/`return`, 불투명 `#pure`, `#code` 정규화, `{{setvar::k}}` 오버라이드 초기화 후 첫 선언 `variables.txt` 기본값→`"null"` 폴백 vs `{{setvar::k::}}` 명시적 빈 문자열, `{{date}}`/`{{time}}` UTC 밀리초 타임스탬프, `{{firstmsgindex}}`), `chatML` 중첩 균형 `<Thoughts>` 제거, 항목별 격리 `@@keep_activate_after_match`/`@@dont_activate_after_match`, `--greeting-index`(MCP `greeting_index`)와 연동된 `@@is_greeting`, `@@indicator`, `{{rollp}}`, 정규식 메타 플래그(`<order N>`·`<move_top>`·`<move_bottom>`·`<cbs>`), 번역 후처리 정규식(`--mode edittrans`), Lua `getCharacterFirstMessage(id, index?)`·`getCharacterLastMessage` 활성 인사말 폴백·`alertInput(id, value, defaultValue?)`·`setFullChat` `chatId` 메타데이터 보존·동적 `upsertLocalLoreBook`, 오프라인 `LLM`/`axLLM`/`simpleLLM` 모의 실행(`--llm-mock <TEXT>` / MCP `llm_mock`)을 지원합니다. `simulate .\my-bot --cases-stdin --json`은 표준 입력의 JSON 배열(예: `[{"message":"도서관"},{"message":"정원"}]`)을 공방 한 번 로드로 처리하며, 상태가 이어지는 멀티턴 시나리오는 `test`를 사용하세요.

[코드 구조와 회귀 테스트](REPO-MAP.md)

## MCP 서버 등록 (Antigravity / Claude Code / Codex)

파일 읽기·쓰기·검색은 에이전트 기본 파일 도구에 맡기고, stdio MCP로는 6개 도메인 도구(`risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_refactor`, `risu_simulate`, `risu_assets`)를 제공합니다.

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

## 개발 및 빌드 (Windows)

**준비물**: Windows, Node.js(`npm`), Rust 툴체인(`cargo`). 전체 CI·릴리스 절차는 `.github/workflows/quality.yml`과 `scripts/release.ps1`을 기준으로 합니다.

```powershell
# 1. 프론트엔드 의존성 설치, 정적 검사, 단위 테스트 및 번들 빌드 (네이티브 빌드 전 선행 필수)
npm.cmd ci
npm.cmd run check
npm.cmd test
npm.cmd run build:web

# 2. Rust 정적 검사, 전체 테스트 및 네이티브 릴리스 바이너리 빌드
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

웹 UI만 브라우저에서 빠르게 확인할 때는 `.\target\release\uifumi.exe serve --port 4320`과 함께 `npm.cmd run dev:web`(`http://127.0.0.1:5175`)을 실행하면 됩니다.
