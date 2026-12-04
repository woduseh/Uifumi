# Uifumi

- 버전 변경, 태그 푸시, GitHub Release 발행, 로컬 설치 바이너리(`%LOCALAPPDATA%\Uisuite\bin\`) 교체는 재연님의 명시적 지시가 있을 때만 수행한다.
- 일반 개발 변경은 `.github/workflows/quality.yml` 통과 후 브랜치 → 커밋 → 푸시 → PR → `quality` CI 통과 → 스쿼시 자동 병합(`--delete-branch`)까지 자율 완주한다. (CI·린트·브랜치 보호·지침 파일 변경은 사전 승인 필요)
