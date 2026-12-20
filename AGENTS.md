# Uifumi

RisuAI 아티팩트(`.charx`, `.risum`, `.risup`, PNG, JSON)를 평문 폴더로 편집·진단·시뮬레이션·제본하고 Uimori 서재와 동기화하는 Rust + Tauri v2 공방·CLI·MCP 도구다(코드·테스트 진입점: [REPO-MAP.md](REPO-MAP.md)).

- 일반 개발 변경은 `.github/workflows/quality.yml` 통과 후 브랜치 → 커밋 → 푸시 → PR → `quality` CI 통과 → 스쿼시 자동 병합(`--delete-branch`)까지 자율 완주한다.
- 버전 릴리스(`scripts/release.ps1`)와 로컬 설치 바이너리(`%LOCALAPPDATA%\Uisuite\bin\`, `npm.cmd run install:local`) 교체도 빌드·테스트·MCP 스모크 검증 통과를 전제로 작업 목표상 자연스럽거나 요청된 경우 `release-suite` 절차에 따라 자율 완주한다.
- CI 게이트(`.github/workflows/quality.yml`), 린트 규칙(`biome.json`), 브랜치 보호 약화 및 복구 불가능한 파괴 작업은 사전 승인을 받는다.
