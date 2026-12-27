# 우이후미 코드 지도

Rust 경로는 `crates/uifumi-core/src/` 기준입니다.

| 작업 | 책임과 확인할 테스트 |
|---|---|
| CLI · MCP · Studio | CLI는 `crates/uifumi-cli/src/main.rs`, MCP는 같은 폴더의 `mcp.rs`에서 `ops.rs`로 연결합니다. Studio는 Tauri와 개발용 HTTP 브리지가 `session.rs`를 공유합니다. 외부 동작은 CLI의 `tests/workspace_safety.rs`, `tests/mcp_stdio.rs`에서 확인합니다. |
| 평문 편집 | `workspace/load.rs`로 읽고 `store.rs`가 편집 전 문서와 디스크 기준을 보관합니다. `workspace/materialize.rs`는 문서 간 차이로 쓰기 대상을 결정하고 실제 파일을 기준으로 충돌을 검사합니다. 캐릭터 온보딩(`onboarding/{config.yaml,index.html,floating-button.html}`) 매핑은 `workspace/mappers.rs`가 담당합니다. 수동 YAML과 미인식 파일 보존은 `tests/targeted_save.rs`에서 검증합니다. |
| 에셋 변경 | `assets.rs`에서 작업을 검증하고 `refactor.rs`가 본문·온보딩 참조와 스코프별 변수명을 변경합니다. 에셋·원문·메타데이터가 함께 저장돼야 합니다. 실패 복구는 `tests/asset_changes.rs`에서 확인합니다. |
| 아카이브 | `archive_io.rs`는 병렬 읽기·임시 파일·에셋 반영, `codec_*.rs`는 바이너리 형식, `workspace/{unpack,pack,residual}.rs`는 평문과 원본 필드의 매핑을 담당합니다. `doctor.rs`는 추출 시 기록한 원본과 실제 재제본한 결과를 독립적으로 읽어 비교합니다. 의미상 같은 표현은 `doctor/canonical.rs`에서 정규화합니다. `ops.rs`의 `audit_single_workspace`는 한 번 읽은 문서를 단계별로 공유합니다. 로컬 제본 미리보기는 `preview_pack`에서 ZIP 헤더를 다시 쓰는 위치까지 계산합니다. `diff.rs`는 두 대상 비교, `tests/charx_metadata.rs`는 ZIP 손상·모듈 에셋 순서 회귀를 다룹니다. |
| 시뮬레이션 | `simulate/mod.rs`에서 턴 순서를 확인합니다. `turn.rs`는 인사말·Lua·CBS 상태, `lore.rs`는 로어 활성화·재귀·주입, `regex_engine.rs`는 정규식 적용, `prompt.rs`는 텍스트와 ChatML 조립을 담당합니다. `simulate/{cbs_eval,lore_decorators}.rs`와 `lua_eval/`은 RisuAI v2026.12 RapidCBS(`panpka` 규격·`{{setvar::k}}` 오버라이드 초기화·`#func`/`call::`·`#code`·`{{date}}`), 항목별 격리 `@@keep_activate_after_match`/`@@dont_activate_after_match`, `chatML` 중첩 `<Thoughts>`, Lua v2026.12 호스트 API를 반영합니다. `test_runner.rs`는 턴 사이 오버라이드 상태를 이어갑니다. `tests/simulation_parity.rs`는 로컬 Uimori·RisuAI 런타임과 비교한 사례를 담습니다. 정적 진단은 `cbs.rs`, `diagnose.rs`, `diagnose_rules.rs`(온보딩 HTML/DOMPurify 검사 포함), `lua_analysis.rs`에서 확인합니다. |
| 서재 | `uimori/mod.rs`에서 연결 유무·등록 방식·사전 점검(`dry_run`)과 Uimori v1.0 네이티브 콘텐츠(`native-work-v1`·`native-persona-v1`·`native-module-v1`)·네이티브 프리셋(`native-semantic`·`native-translation-v1`) 목록 제외, `resource_kind` 자동 판별 및 메타데이터 기반 Pull 가드를 처리합니다. `sync_assets.rs`는 에셋 해시·캐시·변경 이미지 전송을 처리합니다. `sync_content.rs`와 `workspace/pack.rs`가 모듈 에셋 순서(`risum_asset_entries`)를 공유합니다. `sync_content.rs`, `sync_preset.rs`는 원격 전용 확장 필드(`package.modules`·`translationGuide`·`appearanceProfiles`·`extensions.uimori`)를 투명 보존하고 선택적 CAS(`expected_revision`) 검증을 거쳐 인플레이스 저장하며 실패 시 구체적인 원인을 반환합니다. 모의 서버 테스트는 `uimori/tests.rs`에 있습니다. |
| Studio | `watcher.rs`에서 파일 알림을 모으고 `session.rs`의 `run_workspace_watcher`에서 최근 저장한 평문과 디스크를 대조합니다. `web/hooks/useWorkspaceSession.ts`는 저장·외부 변경·충돌 처리를 조율합니다. `web/lib/{doc-diff,merge-doc}.ts`는 패치와 병합, `web/hooks/useItemSelection.ts`와 `CodeEditorInner.tsx`는 항목 선택과 편집 위치, `useUimoriSync.ts`는 원격 반영, `CharacterOnboardingStudio.tsx`는 캐릭터 온보딩 편집을 관리합니다. `web/components/__tests__/{hardening-ui,editor-sync}.test.tsx`에서 지연 응답·선택·종료를 검증합니다. Rust DTO 변경 시 `ts_contract.rs`로 `web/lib/generated-types.ts`를 갱신하세요. |

합성 카드와 모듈로 해체·재제본·`doctor` 시간을 재려면 `cargo run --release -p uifumi-core --example perf_bench`를 실행하세요. 실제 아카이브의 최대 작업 집합은 파일마다 새 프로세스로 `uifumi doctor --json <파일>`을 실행해 비교합니다.

코어의 통합 테스트는 `crates/uifumi-core/tests/`에 있습니다. 실제 작품을 검증할 때 변경 작업은 임시 복사본에서 수행하세요. 실행 중 I/O 실패 복구의 범위에는 정전이나 프로세스 강제 종료가 포함되지 않습니다.
