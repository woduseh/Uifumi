import { ArrowLeft, Check, Copy } from 'lucide-react';
import { useState } from 'react';
import { maskUserPath } from '../lib/format';

interface OnboardingViewProps {
  cliPath: string;
  homeDir?: string;
  onClose: () => void;
  onNotify: (msg: string) => void;
}

const FOLDER_TREE = `my-bot/
├── uifumi.yaml              # 작품 이름, 포맷 종류, 태그, 프리셋 파라미터
├── description.md           # 캐릭터 설명 / 메인 프롬프트
├── first-message.md         # 첫 메시지 (.charx)
├── global-note.md           # 글로벌 노트
├── variables.txt            # 기본 변수 (key=value)
├── toggles.txt              # 커스텀 토글 정의
├── greetings/               # 대체 인사말 (001.md, 002.md ...)
├── lorebook/                # 폴더 = OS 하위 디렉토리, 항목 = YAML 프론트매터 + .md
├── scripts/
│   ├── lua/                 # Lua 섹션별 .lua 파일
│   └── regex/               # 정규식 규칙별 .yaml 파일
├── styles/background.html   # 배경 HTML 및 CSS
├── assets/                  # 원본 이름과 확장자가 유지된 이미지 에셋
└── .uifumi/raw.json         # 미지원 확장 필드 무손실 보존 스냅샷`;

export function OnboardingView({ cliPath, homeDir, onClose, onNotify }: OnboardingViewProps) {
  const [copied, setCopied] = useState(false);

  const effectivePath = cliPath || 'D:\\Tools\\uifumi\\uifumi.exe';
  const displayPath = maskUserPath(effectivePath, homeDir);

  const actualMcpJson = JSON.stringify(
    {
      mcpServers: {
        uifumi: {
          command: effectivePath,
          args: ['mcp'],
        },
      },
    },
    null,
    2,
  );

  const displayMcpJson = JSON.stringify(
    {
      mcpServers: {
        uifumi: {
          command: displayPath,
          args: ['mcp'],
        },
      },
    },
    null,
    2,
  );

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(actualMcpJson);
      setCopied(true);
      onNotify('실제 실행 경로가 반영된 MCP 설정 JSON을 클립보드에 복사했습니다.');
      window.setTimeout(() => setCopied(false), 2000);
    } catch {
      onNotify('클립보드 복사에 실패했습니다.');
    }
  };

  return (
    <main className="onboarding-view">
      <div className="onboarding-inner">
        <div className="onboarding-header">
          <div>
            <h1>Uifumi 공방 안내</h1>
            <p>
              압축 아카이브를 평문 폴더로 열어 사람과 AI 에이전트가 같은 파일을 다듬고, 한 번의
              제본으로 다시 RisuAI 규격 파일로 묶는 작업 흐름입니다.
            </p>
          </div>
          <button type="button" className="btn-subtle" onClick={onClose}>
            <ArrowLeft size={15} />
            <span>돌아가기</span>
          </button>
        </div>

        <section className="onboarding-section">
          <h2>1. 평문 공방 작업 흐름</h2>
          <div className="flow-steps">
            <div className="flow-step">
              <span className="flow-step-title">아카이브 해체</span>
              <span className="flow-step-desc">
                .charx, .risum, .risup, PNG 카드를 창에 끌어다 놓거나 풀어 열면 로어북과 프롬프트가
                개별 파일로 나뉩니다.
              </span>
            </div>
            <div className="flow-step">
              <span className="flow-step-title">동시 편집과 자동 감지</span>
              <span className="flow-step-desc">
                Uifumi에서 고치면 즉시 디스크에 저장되고, Antigravity나 Claude Code가 파일을 고치면
                앱 화면도 자동으로 갱신됩니다.
              </span>
            </div>
            <div className="flow-step">
              <span className="flow-step-title">진단 후 원본 규격 제본</span>
              <span className="flow-step-desc">
                F6 전체화면 진단실에서 CBS·Lua·에셋 참조를 점검한 뒤 Ctrl+E로 원본 확장 필드가
                보존된 아카이브를 생성합니다.
              </span>
            </div>
          </div>

          <div className="code-block-box">
            <div className="code-block-head">
              <span>표준 공방 폴더 구조</span>
            </div>
            <pre className="code-block-pre">{FOLDER_TREE}</pre>
          </div>
        </section>

        <section className="onboarding-section">
          <h2>2. 외부 AI 에이전트(MCP) 연결</h2>
          <p>
            파일 읽기와 수정은 에이전트의 기본 파일 도구가 처리하고, Uifumi MCP 서버는
            해체·제본·정적 진단·시뮬레이션·에셋 최적화·Danbooru 태그 검색 6가지 도메인 작업만 가볍게
            담당합니다.
          </p>

          <div className="code-block-box">
            <div className="code-block-head">
              <span>Antigravity, Claude Code, Codex 설정 예시</span>
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 28 }}
                onClick={handleCopy}
              >
                {copied ? <Check size={14} /> : <Copy size={14} />}
                <span>{copied ? '복사됨' : '실제 경로 JSON 복사'}</span>
              </button>
            </div>
            <pre className="code-block-pre">{displayMcpJson}</pre>
          </div>

          <table className="plain-table">
            <thead>
              <tr>
                <th>MCP 도구</th>
                <th>역할</th>
              </tr>
            </thead>
            <tbody>
              <tr>
                <td className="mono-cell">risu_unpack / risu_pack</td>
                <td>아카이브와 평문 공방 폴더 간 무손실 해체 및 제본</td>
              </tr>
              <tr>
                <td className="mono-cell">risu_diagnose</td>
                <td>CBS 문법, Lua AST 문법, 정규식, 누락 에셋, 미정의 변수 일괄 진단</td>
              </tr>
              <tr>
                <td className="mono-cell">risu_simulate</td>
                <td>유저 입력에 따른 로어북 활성화, CBS 치환, 정규식 변환 및 토큰 추정</td>
              </tr>
              <tr>
                <td className="mono-cell">risu_assets</td>
                <td>에셋 목록 조회, 일괄 WebP 용량 최적화, 출력식 마법사 분석 및 적용</td>
              </tr>
              <tr>
                <td className="mono-cell">danbooru_tag</td>
                <td>내장 오프라인 Danbooru 태그 사전 검색 및 유효성 검증</td>
              </tr>
            </tbody>
          </table>
        </section>

        <section className="onboarding-section">
          <h2>3. 핵심 단축키</h2>
          <table className="plain-table">
            <thead>
              <tr>
                <th>단축키</th>
                <th>동작</th>
              </tr>
            </thead>
            <tbody>
              <tr>
                <td className="mono-cell">Ctrl + K</td>
                <td>빠른 이동 팔레트 (로어북, 인사말, 정규식, 프롬프트 블록 즉시 점프)</td>
              </tr>
              <tr>
                <td className="mono-cell">Ctrl + S</td>
                <td>현재 변경사항 즉시 디스크 저장 (평소에도 자동 저장됨)</td>
              </tr>
              <tr>
                <td className="mono-cell">Ctrl + E</td>
                <td>현재 공방을 .charx / .risum / .risup 아카이브로 제본</td>
              </tr>
              <tr>
                <td className="mono-cell">F5</td>
                <td>첫 메시지 전체화면 미리보기 열기 / 닫기</td>
              </tr>
              <tr>
                <td className="mono-cell">F6</td>
                <td>전체화면 진단 및 시뮬레이션실 열기 / 닫기</td>
              </tr>
            </tbody>
          </table>
        </section>

        <div className="form-actions">
          <button type="button" className="btn-primary" onClick={onClose}>
            작업대로 돌아가기
          </button>
        </div>
      </div>
    </main>
  );
}
