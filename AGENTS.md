# Uifumi (우이후미)

Uifumi는 RisuAI 아티팩트(`.charx`, `.risum`, `.risup`) 전용 Windows 네이티브 제본·편집 공방이자 초경량 CLI·MCP 도구다.

## 설계 목표

1. **Unpacked-First (평문 폴더가 유일한 원본)**: 모든 아티팩트를 `uifumi.yaml`, 마크다운, YAML, Lua, 에셋 디렉터리로 분해해 GUI와 외부 AI 에이전트가 같은 평문 파일을 안전하게 함께 편집한다.
2. **무손실 왕복 보존 (Zero-Loss Round-Trip)**: 미지원 확장 필드, `x_meta`, `.risup` 압축 모드·Envelope 메타데이터는 `.uifumi/raw.json`에 보존해 `unpack → pack` 왕복 시 데이터 손실이 없도록 지킨다.
3. **경량 단일 목적 유지**: 아티팩트 제본·편집 본업 외의 런타임·인프라 복잡도(예: 내장 터미널, 자동 업데이터, 다중 프로필 MCP 래퍼)를 들이지 않는다.
4. **초경량 6-Tool MCP**: 파일 읽기·쓰기·검색은 에이전트 기본 도구에 맡기고, `uifumi.exe mcp`는 `risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_simulate`, `risu_assets`, `danbooru_tag` 6개 도메인 도구만 노출한다.

## 검증 기준

변경 범위에 맞는 검사가 통과하는 것을 완료 기준으로 삼는다. 테스트는 코덱 무손실 왕복, 파서(프론트매터·섹션·CBS), 정적 진단·시뮬레이터 불변식에 집중해 간결하게 유지한다.

- 프론트엔드(`web/`): `npm.cmd run check && npm.cmd run build:web`
- Rust 코어·CLI·데스크톱: `cargo clippy --workspace --all-targets && cargo test --workspace`
- 릴리스 바이너리 패키징: `cargo build --workspace --release` (`src-tauri`가 `dist/`를 임베드하므로 프론트엔드 변경 시 `build:web` 선행 필요)
