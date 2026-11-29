# Uifumi (우이후미)

Uifumi는 RisuAI 아티팩트(`.charx`, `.risum`, `.risup`) 전용 Windows 네이티브 제본·편집 공방이자 초경량 CLI·MCP 도구다.

## 핵심 설계 원칙

1. **Unpacked-First (평문 폴더가 유일한 원본)**: `.charx`, `.risum`, `.risup` 아카이브를 `uifumi.yaml`, 마크다운, YAML, Lua, 에셋 디렉터리로 완전 분해해 편집한다. 데스크톱 GUI와 외부 AI 에이전트(Antigravity, Claude Code, Codex)는 모두 이 폴더의 평문 파일만 읽고 쓴다.
2. **무손실 왕복 보존 (Zero-Loss Round-Trip)**: 미지원 확장 필드, `x_meta`, `.risup` 압축 모드 및 Envelope 메타데이터는 `.uifumi/raw.json`에 보존해 `unpack → pack` 왕복 시 데이터 손실이 발생하지 않도록 지킨다.
3. **경량 단일 목적 구조**: 내장 터미널(`node-pty`), 자동 업데이터, 다중 프로필 MCP 래퍼, 구현을 그대로 복제하는 과잉 테스트를 두지 않는다.
4. **초경량 6-Tool MCP**: 파일 읽기·쓰기·검색은 에이전트의 기본 파일 도구에 맡기고, MCP(`uifumi.exe mcp`)는 `risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_simulate`, `risu_assets`, `danbooru_tag` 6개 도메인 도구만 노출한다.

## 검증 명령

- 프론트엔드 검사 및 빌드 (네이티브 빌드 전 선행 필수): `npm.cmd run check && npm.cmd run build:web`
- Rust 정적 검사 및 테스트: `cargo clippy --workspace --all-targets && cargo test --workspace`
- 전체 네이티브 릴리스 빌드: `cargo build --workspace --release`
- 테스트는 코덱 무손실 왕복, 파서(프론트매터·섹션·CBS), 정적 진단·시뮬레이터 불변식만 간결하게 유지한다.
