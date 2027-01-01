# Uifumi (우이후미)

[English](README.md) · **한국어**

우이후미는 RisuAI 캐릭터 카드, 모듈, 프롬프트 프리셋을 평문 폴더로 풀어 편집하는 Windows용 Studio·CLI·MCP 서버입니다. 같은 공방을 Studio와 외부 편집기, AI 에이전트로 함께 편집하고, RisuAI 파일로 다시 제본하거나 [Uimori](https://github.com/woduseh/Uimori) 서재에 반영할 수 있습니다.

| 가져올 파일 | 공방 종류 | 제본 결과 |
|---|---|---|
| 캐릭터 카드 (`.charx`, 카드 정보가 든 PNG, JSON) | `charx` | `.charx` |
| 모듈 (`.risum`) | `risum` | `.risum` |
| 프롬프트 프리셋 (`.risup`) | `risup` | `.risup` |

RisuAI에서 내보낸 **채팅 JSON**(`risuChat`, `risuAllChats` v1·v2)은 우이모리 대상 봇 메뉴의 **RisuAI 채팅 가져오기**에서 원본 파일을 선택하세요. 우이후미는 대화와 메모가 배포 카드에 섞이지 않도록 해체를 거부하며, 이전 버전에서 채팅을 카드로 잘못 해체한 흔적이 남은 공방도 제본하지 않습니다. 이미 만든 배포본은 공유 전에 확인하세요.

**사용자 페르소나 전용 PNG**는 RisuAI의 사용자 페르소나 가져오기나 Uimori v1.6.1+ 서재 가져오기로 여세요. 이 파일은 PNG의 `persona` 키에 이름·페르소나 프롬프트·선택적 메모를 담습니다. 우이후미는 `chara` 또는 `ccv3` 키가 있으면 캐릭터 카드로 열고 PNG 원본을 아이콘으로 보존합니다. 두 형식의 정보를 함께 넣은 PNG라면 공유 전에 메타데이터를 확인하세요.

## 시작하기

[최신 릴리스](https://github.com/woduseh/Uifumi/releases/latest)의 Windows x64 ZIP을 풀면 `uifumi-studio.exe`와 `uifumi.exe`가 들어 있습니다. Studio 첫 화면에서 **아카이브 풀어 열기**, **공방 폴더 열기**, **새 공방 만들기** 중 하나를 선택하세요.

ZIP을 푼 폴더의 PowerShell에서 `.\uifumi.exe --help`로 명령 목록을 확인할 수 있습니다. 소스에서 빌드했다면 `target\release` 폴더로 이동하세요. 다음 예제는 서버나 모델을 호출하지 않습니다. `my-bot`, `imported-bot`, `story.charx`가 없는 곳에서 실행하세요. `pack`은 같은 이름의 출력 파일을 교체합니다.

```powershell
.\uifumi.exe init .\my-bot --kind charx --name "새 작품"
.\uifumi.exe diagnose .\my-bot
.\uifumi.exe simulate .\my-bot --message "도서관에 들어갔다" --mode editdisplay --seed 42
.\uifumi.exe pack .\my-bot .\story.charx
.\uifumi.exe doctor .\story.charx
.\uifumi.exe unpack .\story.charx .\imported-bot --verify
.\uifumi.exe diff .\story.charx .\imported-bot
```

- 기존 파일이 있다면 `unpack`에 원본 파일과 새 공방 경로를 지정해 시작하세요. `init`, `unpack`, `pull-uimori`는 새 경로나 빈 폴더를 받습니다. 기존 공방을 교체할 때만 `--overwrite`(MCP `overwrite: true`)를 사용하세요. 기존 공방은 같은 상위 폴더에 통째로 백업되며 결과의 `backup_dir`에 경로가 표시됩니다. 이전 서재 연결과 에셋은 새 공방으로 넘어가지 않습니다. 파일이 들어 있는 일반 폴더, 저장소 루트, 심볼릭 링크는 교체할 수 없습니다.
- Studio에서 저장 중 이어 쓴 내용은 다음 저장에 반영됩니다. 외부 편집과 충돌하면 파일별로 **디스크 채택** 또는 **내 편집 유지**를 선택하세요. 검토 중 같은 파일이 다시 바뀌면 최신 차이를 확인한 뒤 다시 선택합니다.
- `unpack --verify`는 해체한 공방을 원본과 대조합니다. MCP의 `risu_unpack`은 `action: "unpack"`에서 기본으로 검증합니다. `doctor`는 실제 재제본한 결과를 다시 읽어 정규화한 메타데이터와 에셋 해시를 비교합니다. 큰 작품은 해체한 공방과 재제본 파일이 함께 들어갈 임시 공간이 필요합니다. 두 대상 간 변경 내용은 `diff`로 확인하세요.

## Unpacked v2 공방 폴더 구조

아래는 세 종류의 공방에서 볼 수 있는 파일을 합친 예시입니다. 종류와 작성한 내용에 따라 일부만 생성됩니다. 일반 파일은 직접 편집하고 순서는 `_order.yaml`에서 바꾸세요. `.uifumi/raw.json`은 별도 파일로 분리하지 않은 확장 필드, `x_meta`, `.risup` 압축 모드를 보존하므로 그대로 두세요. `.risup`을 읽고 쓸 때는 알려진 API 키 필드를 제거합니다.

```text
my-bot/
├── uifumi.yaml                 # 포맷 v2 매니페스트: 작품 이름, 버전, 태그, 프리셋 파라미터
├── description.md              # 캐릭터/모듈 설명 (.risup은 main-prompt.md)
├── first-message.md            # 첫 메시지 (.charx), .risup은 jailbreak.md
├── personality.md              # 캐릭터 성격 (.charx, 비어 있지 않을 때만 생성)
├── scenario.md                 # 시나리오 (.charx, 비어 있지 않을 때만 생성)
├── global-note.md              # 글로벌 노트 (.charx, .risup)
├── creator-notes.md            # 제작자 코멘트 (.charx)
├── example-message.md          # 대사 예시 (.charx)
├── variables.txt               # 기본 변수 (key=value)
├── toggles.txt                 # 커스텀 토글 정의
├── greetings/                  # 대체 인사말 (.md) + _order.yaml
├── onboarding/                 # 캐릭터 온보딩 config.yaml, index.html, floating-button.html (.charx, 존재 시)
├── lorebook/                   # 로어 폴더, YAML 프론트매터가 있는 .md 항목, _order.yaml
├── prompts/                    # 프롬프트 템플릿 블록 (.risup) + _order.yaml
├── scripts/
│   ├── lua/                    # Lua 트리거 (.lua) + _order.yaml
│   ├── regex/                  # 정규식 규칙 (.yaml) + _order.yaml
│   └── triggers.json           # 비-Lua 구조화 트리거 및 슬롯 순서 (존재 시)
├── styles/background.html      # 배경 HTML 및 CSS (.charx, .risum)
├── assets/                     # 이미지·미디어 에셋
└── .uifumi/
    ├── raw.json                # 평문으로 분리하지 않은 원본 데이터
    ├── uimori-link.json        # 서버 주소·서재 항목 ID·리비전·에셋 캐시 (연결 시)
    └── tests/*.yaml            # 선언형 멀티턴 시뮬레이션 테스트 스위트 (존재 시)
```

## 진단과 시뮬레이션

`diagnose`는 CBS, Lua, 정규식, 로어북, 온보딩 HTML·설정, 에셋·변수 참조를 검사합니다. `.\uifumi.exe audit .\my-bot --only-issues`로 왕복 검사, 정적 진단, 시뮬레이션, 작성해 둔 테스트를 한 번에 실행할 수 있습니다.

`simulate`는 RisuAI v2026.12와 Uimori의 Risu 동작을 로컬에서 점검합니다. 턴마다 Lua 실행 환경을 새로 만들므로, 서버가 유지하는 Lua 전역 상태에 의존하는 코드는 실제 채팅에서도 확인하세요.

- `--seed 42`로 Lua·CBS 난수를 재현하고 시각을 2000-01-01 00시 UTC로 고정합니다. `--greeting-index -1`은 기본 인사말, `0`은 첫 번째 대체 인사말입니다.
- `--var hp=100`으로 채팅 변수를 지정하고 `--llm-mock "응답"`으로 Lua의 `LLM`·`axLLM`·`simpleLLM` 반환값을 정할 수 있습니다. 번역 후처리 정규식은 `--mode edittrans`로 점검합니다.
- 독립적인 입력 여러 건은 `'[{"message":"library"},{"message":"garden"}]' | .\uifumi.exe simulate .\my-bot --cases-stdin --json`으로 한 번에 실행합니다.

턴 사이에 변수와 대화 기록을 이어 가려면 아래 내용을 `my-bot\.uifumi\tests\key.yaml`로 저장하고 `.\uifumi.exe test .\my-bot`을 실행하세요. 시나리오가 없는 새 공방에서 `test`를 실행하면 종료 코드 1을 반환합니다.

```yaml
scenarios:
  - name: 열쇠 보관
    seed: 42
    turns:
      - user: 열쇠를 줍는다
        input_text: "{{setvar::key::brass}}"
        expect:
          vars: {key: brass}
      - user: 열쇠를 확인한다
        input_text: "{{getvar::key}}"
        expect:
          output_contains: ["brass"]
```

`.\uifumi.exe rename-var .\my-bot hp health --scope chat`은 채팅 변수 참조를 온보딩까지 포함해 변경합니다. 범위는 `all`, `chat`, `temp`, `toggle` 중 선택합니다. `.\uifumi.exe optimize-webp .\my-bot`은 이미지와 본문 참조를 함께 바꾸며 기본은 손실 압축(품질 85)입니다. 무손실 변환은 `--lossless`를 추가하세요. 둘 다 공방 파일을 수정합니다.

## Uimori 서재와 동기화

Uimori 1.x 서재에서 Risu 형식의 봇·페르소나·모듈·프리셋을 동기화합니다. Uimori 네이티브 작품·페르소나·모듈과 네이티브 창작·번역 프리셋은 목록과 `audit --all-uimori`에서 제외되며 직접 ID를 지정해도 가져오거나 갱신할 수 없습니다. 네이티브 자료는 Uimori 스튜디오 또는 Uimori MCP(`resource_read`, `resource_patch`, `resource_save`)에서 편집하세요.

CLI는 `--url`(MCP `base_url`), `UIMORI_URL`, `UIMORI_PUBLIC_ORIGIN`, `http://127.0.0.1:4310` 순으로 서버 주소를 결정합니다. 원격 서버는 HTTPS 주소를 사용하세요. 인증이 필요하면 `UIMORI_ACCESS_TOKEN` 환경 변수에 토큰을 설정하거나 `--token-env`로 다른 변수의 이름을 지정합니다.

```powershell
$server = 'http://127.0.0.1:4310'
.\uifumi.exe list-uimori --url $server
$itemId = Read-Host '목록에서 가져올 항목 ID'
.\uifumi.exe pull-uimori .\from-library --id $itemId --url $server
```

`pull-uimori`와 `audit --uimori-id`는 `--kind`(MCP `resource_kind`)를 생략하면 `content`를 먼저 조회하고 HTTP 404일 때 `prompt-preset`을 시도합니다.

**서재에 반영하려면** 편집 후 `.\uifumi.exe push-uimori .\from-library --url $server`를 실행하세요. 연결된 공방은 서버에서 최신 리비전을 읽어 그 버전에 로컬 본문을 반영합니다. 서버에서 따로 수정한 같은 본문은 덮어쓸 수 있습니다. 연결된 대상이 사라지거나 형식이 맞지 않으면 중단합니다.

| 원하는 작업 | CLI | MCP `risu_pack`의 `action: "uimori_push"` |
|---|---|---|
| 직접 확인한 리비전과 같을 때만 반영 | `--expected-revision 7` | `expected_revision: 7` |
| 가져오지 않고 기존 항목에 반영 후 연결 | `--target-id $itemId` | `target_id` 또는 `uimori_id` |
| 새 항목으로 별도 등록 후 연결 | `--create-new` | `create_new: true` |
| 캐시를 무시하고 에셋 해시 다시 계산 | `--force-rehash` | `force_rehash: true` |
| 로컬 에셋을 건너뛰고 원격 에셋 유지 | `--keep-remote-assets` | `keep_remote_assets: true` |
| 로컬 에셋이 비었을 때 원격 에셋 전체 삭제 | `--allow-empty-assets` | `allow_empty_assets: true` |
| 서재에 저장하지 않고 반영 계획 확인 | — | `dry_run: true` |

- 연결이 없는 공방은 첫 푸시 때 새 항목을 만듭니다. 새 `.charx`는 기본적으로 봇으로 등록합니다. CLI는 신규 봇에 테스트 채팅도 만듭니다. 채팅 생성을 건너뛰려면 `--no-chat`을 추가하세요. MCP는 `create_chat: true`일 때만 채팅을 만듭니다.
- 기존 콘텐츠를 갱신하면 연결 모듈, 번역 가이드, 외형 프로필 등 서재 전용 정보를 유지합니다. 서재에만 있는 온보딩도 보존합니다. 이 공방에서 한 번이라도 가져오거나 푸시한 온보딩은 로컬에서 지운 뒤 다시 푸시하면 서재에서도 삭제됩니다.
- 기존 콘텐츠의 에셋을 갱신할 때는 변경된 이미지와 서버에 없는 이미지를 전송합니다(PNG·JPEG·WebP·GIF·AVIF, 개당 최대 90 MiB). 원격에 에셋이 있고 로컬 `assets/`가 비었다면 유지 또는 전체 삭제를 명시해야 합니다.
- CLI의 `--watch`는 **시작 즉시 한 번 푸시**한 뒤 로컬 변경을 계속 반영합니다. `Ctrl+C`로 종료하며 `--create-new`, `--expected-revision`과 함께 쓸 수 없습니다. Studio의 **Live Link**는 연결된 공방을 저장할 때 자동 반영하며 서버 주소가 다르거나 세 번 연속 실패하면 중지됩니다.

### 새 항목 등록 결과 읽기

카드·모듈·프리셋은 Uimori가 지원하지 않는 항목이 있어도 기존처럼 등록됩니다(`allowPartial: true`). CLI와 MCP 결과의 `warnings`에서 요약을, `unsupported_findings`에서 준비 응답 중 `level: "unsupported"`인 각 항목의 코드·설명과 전달된 매개변수(`code`, `message`, `params`)를 확인하세요. 예를 들어 이미지는 제외되고 프리셋 블록은 저장돼도 실행되지 않을 수 있습니다. 빈 목록은 생략합니다. MCP 배치는 `items`별로, Studio는 등록 완료 안내를 펼쳐 확인합니다. 새 항목의 `dry_run`은 로컬 제본만 점검하므로 서버의 미지원 항목과 최종 저장 형식은 실제 등록 후에 알 수 있습니다.

`--kind persona`(MCP `content_kind: "persona"`)는 **캐릭터 카드를 페르소나 역할로 등록**합니다. 사용자 페르소나 전용 PNG는 지원하지 않습니다. Uimori는 간단한 카드를 네이티브 페르소나로 자동 변환할 수 있고, 설명에 동적 CBS가 있거나 Uimori v1.6.1+에서 성격·시나리오·첫 메시지 등 카드 고유 텍스트가 있으면 Risu 형식으로 유지합니다. 우이후미는 먼저 `target_id`를 `.uifumi/uimori-link.json`에 저장하고, 서버에서 확인한 결과를 `persona_sync`로 알려드립니다.

| `persona_sync` | 다음 작업 |
|---|---|
| `risu` | 같은 항목에 계속 동기화할 수 있습니다. |
| `native` | **원본 공방을 보관하세요.** `native-persona-v1`로 변환하면 일부 카드 메타데이터나 필드(Uimori 1.6.0에서는 성격·시나리오·첫 메시지 등)가 남지 않을 수 있습니다. 서재에서 `.charx`로 다시 내보내거나 우이후미에서 갱신할 수 없습니다. Uimori 스튜디오나 MCP에서 편집하세요. |
| `unknown` | 등록은 끝났지만 저장 형식을 확인하지 못했습니다. 원본을 보관하세요. 일반 푸시는 같은 ID를 다시 조회하고 Risu일 때만 변경 사항을 반영합니다. `--create-new`는 별도 항목을 만들므로 재시도할 때 빼세요. |

`native`와 `unknown`에서는 첫 등록 후 CLI 감시가 시작되지 않고 Studio의 Live Link가 중지됩니다. 기존 항목의 수동 갱신은 저장해 둔 상태와 무관하게 서버에서 형식을 다시 확인합니다.

## MCP 서버 등록

MCP 클라이언트에서 `uifumi.exe`를 `mcp` 인자와 함께 실행하도록 설정합니다. 연결 방식은 표준 입출력(stdio)입니다. 도구의 파일·폴더 인자는 절대 경로를 사용하세요. 공방 파일을 직접 읽고 수정할 때는 에이전트의 파일 도구를 사용합니다. 변수명 변경이나 에셋 작업은 `dry_run: true`로 변경 범위를 먼저 확인할 수 있습니다.

| 도구 | `action` |
|---|---|
| `risu_unpack` | `unpack`, `init`, `uimori_list`, `uimori_pull` |
| `risu_pack` | `pack`, `uimori_push` |
| `risu_diagnose` | `inspect`, `diagnose`, `roundtrip`, `audit`, `diff` |
| `risu_refactor` | `rename_variable` |
| `risu_simulate` | `run`, `regex`, `test` |
| `risu_assets` | `list`, `preview`, `optimize_webp`, `import`, `rename`, `delete` |

Codex CLI에 등록하려면 ZIP을 푼 폴더의 PowerShell에서 `codex mcp add uifumi '--' (Resolve-Path .\uifumi.exe).Path mcp`를 실행하세요. `mcpServers` 형식의 JSON 설정을 쓰는 클라이언트는 실행 파일 경로를 바꿔 아래 예제를 사용하세요.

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

[CI](.github/workflows/quality.yml)에서는 Node.js 24와 Rust 툴체인(Clippy 포함)을 사용합니다. 저장소 루트에서 실행하세요. Studio는 `dist/`를 내장하므로 Rust 릴리스 빌드 전에 웹 번들을 갱신합니다.

```powershell
npm.cmd ci
npm.cmd run check
npm.cmd test
npm.cmd run build:web

cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

브라우저에서 UI를 개발할 때는 저장소 루트의 두 터미널에서 각각 `.\target\release\uifumi.exe serve --port 4320`과 `npm.cmd run dev:web`을 실행하고 `http://127.0.0.1:5175`를 엽니다. `npm.cmd run install:local`은 [릴리스 스크립트](scripts/release.ps1)의 로컬 설치 모드로 두 실행 파일을 `%LOCALAPPDATA%\Uisuite\bin`에 복사합니다.

[코드 구조와 회귀 테스트](REPO-MAP.md)
