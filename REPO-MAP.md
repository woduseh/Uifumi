# 우이후미 코드 지도

실행 예제와 빌드 순서는 [한국어 README](README.ko.md)에 있습니다. 별도 경로가 없는 Rust 파일은 [코어 소스](crates/uifumi-core/src/), `tests/`는 [코어 통합 테스트](crates/uifumi-core/tests/) 기준입니다.

## 진입점

| 작업 | 구현과 회귀 테스트 |
|---|---|
| CLI | [main.rs](crates/uifumi-cli/src/main.rs)가 인자, 종료 코드, `--watch`를 처리합니다. [workspace_safety.rs](crates/uifumi-cli/tests/workspace_safety.rs)에서 대상 폴더 보호·백업, 원격 항목 소실과 리비전 충돌, `--cases-stdin` 순서를 확인합니다. |
| MCP | [mcp.rs](crates/uifumi-cli/src/mcp.rs)에 도구 이름, 입력 스키마, 프로토콜 협상이 있습니다. [ops.rs](crates/uifumi-core/src/ops.rs)는 도구별 요청과 CLI가 공유하는 작업을 처리합니다. [mcp_stdio.rs](crates/uifumi-cli/tests/mcp_stdio.rs)에서 실제 프로세스 응답을, [cli_diagnose_parity.rs](crates/uifumi-cli/tests/cli_diagnose_parity.rs)에서 진단 결과를 확인합니다. |
| Studio | [web/lib/api.ts](web/lib/api.ts)에서 [Tauri](src-tauri/src/lib.rs) 또는 [개발용 HTTP 브리지](crates/uifumi-cli/src/serve.rs)를 거쳐 [session.rs](crates/uifumi-core/src/session.rs)에 요청을 보냅니다. Rust와 TypeScript 사이의 자료형은 `ts_contract.rs`에서 대조합니다. |

## 공방과 아카이브

| 작업 | 구현과 회귀 테스트 |
|---|---|
| 평문 읽기·쓰기 | `workspace/load.rs`에서 공방과 변경된 경로를 읽습니다. `store.rs`는 공방별 잠금, 편집 전 문서와 디스크 기준을 보관합니다. `workspace/materialize.rs`가 문서 간 차이로 쓰기 대상을 고르고 실제 파일과 비교합니다. 직접 작성한 YAML과 기존 경로, 도구가 인식하지 못한 파일의 보존은 `tests/targeted_save.rs`에서 검증합니다. |
| 온보딩·트리거 | `workspace/mappers.rs`가 Risu 필드와 편집 모델을 변환합니다. `workspace/load.rs`와 `workspace/materialize.rs`에서 `onboarding/`의 `config.yaml`, `index.html`, `floating-button.html`을 읽고 씁니다. Lua와 구조화 트리거를 분리할 때는 `workspace/triggers.rs`, 편집 화면은 [CharacterOnboardingStudio.tsx](web/components/CharacterOnboardingStudio.tsx)를 확인하세요. |
| 변수와 에셋 | `refactor.rs`가 온보딩을 포함한 변수·에셋 참조를 바꿉니다. `assets.rs`에서 에셋·본문·메타데이터를 함께 갱신합니다. 실행 중 I/O 실패 복구는 `tests/asset_changes.rs`에서 검증합니다. 정전·프로세스 강제 종료는 이 복구 범위에 포함되지 않습니다. |
| 해체·제본 | `archive_io.rs`는 병렬 읽기·임시 파일·에셋 반영, `codec_*.rs`는 바이너리 형식, `workspace/{unpack,pack,residual}.rs`는 평문과 원본 필드의 매핑을 담당합니다. `preview_pack`은 ZIP 헤더를 다시 쓰는 위치까지 계산합니다. ZIP 손상과 모듈 에셋 순서는 `tests/charx_metadata.rs`, 형식별 왕복은 `tests/property_invariants.rs`를 확인하세요. |
| 검증·비교 | `doctor.rs`의 `unpack_and_verify_fast`는 추출한 공방을 원본과 대조합니다. `doctor`는 재제본한 아카이브를 다시 읽고 `doctor/canonical.rs`로 의미상 같은 표현을 정규화합니다. `ops.rs`의 `audit_single_workspace`는 한 번 읽은 문서를 단계별로 공유합니다. 서로 다른 두 대상의 비교는 `diff.rs`에서 처리합니다. |
| 경로·실행 제한 | `tests/security_and_cas.rs`에서 에셋 경로, 압축 해제 한도, Lua 실행 제한, 외부 변경이 있는 파일의 저장과 이미지 변환 차단을 확인합니다. |

## 진단과 시뮬레이션

- `cbs.rs`, `diagnose.rs`, `diagnose_rules.rs`, `lua_analysis.rs`에서 구문과 참조를 검사합니다. 온보딩 HTML과 DOMPurify 관련 진단은 `diagnose_rules.rs`를 확인하세요.
- `simulate/mod.rs`의 `simulate_turn_with_overrides`가 턴 순서를 정합니다. `simulate/turn.rs`에서 인사말과 Lua 입력을 준비하고 `lua_eval/`에서 트리거와 호스트 API를 실행합니다. `simulate/cbs_eval.rs`는 RapidCBS 함수 호출, `{{setvar::k}}` 초기화와 `{{setvar::k::}}` 빈 값 등을 평가합니다.
- `simulate/{lore,lore_decorators}.rs`가 로어 활성화와 주입을, `simulate/prompt.rs`가 본문과 ChatML 조립을, `simulate/regex_engine.rs`가 정규식 적용을 담당합니다. `@@position pt_*`에 대응하는 블록이 없는 경우의 활성화 순서는 `tests/simulation_parity.rs`에서 검증합니다.
- `test_runner.rs`는 시나리오 안에서 대화 기록, 변수, 토글, 난수 상태를 다음 턴으로 넘깁니다. 프롬프트 조립 단계의 변수 변경은 다음 턴에 반영되지 않습니다. 독립 사례와 여러 턴의 재현성은 `tests/simulation_parity.rs`에서 확인합니다.

## 서재 연동과 편집 충돌

- `uimori/env.rs`와 `uimori/client.rs`는 서버 주소·인증을, `uimori/deeplink.rs`는 `uifumi://` 링크를 처리합니다. `uimori/mod.rs`에서 새 항목 등록과 기존 항목 갱신을 나누고 `dry_run`, 리비전 확인, `resource_kind` 자동 판별을 처리합니다. 네이티브 콘텐츠(`native-work-v1`, `native-persona-v1`, `native-module-v1`)와 프리셋(`native-semantic`, `native-translation-v1`)의 목록 제외·가져오기 차단도 이곳에서 확인하세요.
- `uimori/sync_content.rs`는 `package.modules`, `translationGuide`, `appearanceProfiles`를 포함한 서버 패키지를 바탕으로 Risu 데이터를 갱신하고 로컬에 없는 `extensions.uimori` 키와 서재에만 있는 온보딩을 보존합니다. 모듈 에셋 순서는 `workspace/pack.rs`의 `risum_asset_entries`를 공유합니다. `uimori/sync_assets.rs`는 이미지 해시 캐시와 변경분 전송, `uimori/sync_preset.rs`는 프리셋 역할을 유지하고 변경된 토글 정의에 맞춰 값을 조정합니다. 모의 서버 회귀 테스트는 `uimori/tests.rs`에 있습니다.
- `watcher.rs`에서 파일 알림을 모으고, `session.rs`의 `run_workspace_watcher`에서 방금 저장한 경로도 디스크와 대조해 같은 파일의 추가 수정·삭제를 감지합니다. `web/hooks/useWorkspaceSession.ts`는 저장 대기 중인 초안과 검토한 충돌을 관리하고, `web/lib/{doc-diff,merge-doc}.ts`에서 패치와 병합을 처리합니다. 충돌 검토 이후 재수정은 `tests/targeted_save.rs`와 [hardening-ui.test.tsx](web/components/__tests__/hardening-ui.test.tsx)를 함께 확인하세요.
- `web/hooks/useItemSelection.ts`와 `web/components/CodeEditorInner.tsx`가 선택 항목과 편집 위치를 유지합니다. 관련 테스트는 [editor-sync.test.tsx](web/components/__tests__/editor-sync.test.tsx)에 있습니다. 수동 푸시·Live Link는 `web/hooks/useUimoriSync.ts`에서 관리합니다.

## 개발 명령

Rust의 자료형을 변경했다면 저장소 루트의 PowerShell에서 [generated-types.ts](web/lib/generated-types.ts)를 갱신한 뒤 일반 검증을 실행하세요.

```powershell
$previous = $env:UPDATE_TS_TYPES
try {
    $env:UPDATE_TS_TYPES = '1'
    cargo test -p uifumi-core ts_contract
} finally {
    $env:UPDATE_TS_TYPES = $previous
}
```

합성 카드와 모듈로 해체·재제본·`doctor` 시간을 재려면 `cargo run --release -p uifumi-core --example perf_bench`를 실행하세요. 아카이브별 최대 작업 집합을 비교할 때는 파일마다 `uifumi.exe doctor --json .\story.charx`를 새 프로세스로 실행하세요. 작품 파일을 변경하는 검증은 임시 복사본에서 수행하세요.
