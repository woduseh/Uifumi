# Uifumi (우이후미)

Uifumi는 RisuAI 아티팩트(`.charx`, `.risum`, `.risup`) 전용 Windows 네이티브 제본·편집 공방이자 초경량 CLI·MCP 도구다.

## 설계 목표

1. **Unpacked-First (평문 폴더가 유일한 원본)**: 모든 아티팩트를 `uifumi.yaml`, 마크다운, YAML, Lua, 에셋 디렉터리로 분해해 GUI와 외부 AI 에이전트가 같은 평문 파일을 안전하게 함께 편집한다.
2. **무손실 왕복 보존 (Zero-Loss Round-Trip)**: 미지원 확장 필드, `x_meta`, `.risup` 압축 모드·Envelope 메타데이터는 `.uifumi/raw.json`에 보존해 `unpack → pack` 왕복 시 데이터 손실이 없도록 지킨다.
3. **경량 단일 목적 유지**: 아티팩트 제본·편집 본업 외의 런타임·인프라 복잡도(예: 내장 터미널, 자동 업데이터, 다중 프로필 MCP 래퍼)를 들이지 않는다.
4. **초경량 6-Tool MCP**: 파일 읽기·쓰기·검색은 에이전트 기본 도구에 맡기고, `uifumi.exe mcp`는 `risu_unpack`, `risu_pack`, `risu_diagnose`, `risu_simulate`, `risu_assets`, `danbooru_tag` 6개 도메인 도구만 노출한다.

## 릴리스 권한과 자율 병합 게이트

- 버전 변경(`Cargo.toml`·`package.json`), 태그 푸시, GitHub Release 발행, 로컬 설치 바이너리(`%LOCALAPPDATA%\Uisuite\bin\`) 교체는 **재연님의 명시적 지시가 있을 때만** 수행한다.
- 일반 개발 변경은 로컬 검증 통과 후 브랜치 생성 → 커밋 → 푸시 → PR 생성 → `quality` 필수 CI 통과 → 스쿼시 자동 병합(`--delete-branch`)까지 자율적으로 완주한다. (CI 설정·린트 규칙·브랜치 보호·지침 파일 변경은 재연님의 승인을 받는다.)

## 검증 기준

변경 범위에 맞는 검사가 통과하는 것을 완료 기준으로 삼는다. 테스트는 코덱 무손실 왕복, 파서(프론트매터·섹션·CBS), 정적 진단·시뮬레이터 불변식에 집중해 간결하게 유지한다.

- 프론트엔드(`web/`): `npm.cmd run check && npm.cmd test && npm.cmd run build:web`
- Rust 코어·CLI·데스크톱: `cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
- 릴리스 바이너리 패키징: `cargo build --workspace --release` (`src-tauri`가 `dist/`를 임베드하므로 프론트엔드 변경 시 `build:web` 선행 필요)
