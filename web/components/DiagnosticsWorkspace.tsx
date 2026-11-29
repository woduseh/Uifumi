import { ArrowLeft, Play, RefreshCw } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import type { DiagnosisReport, SimulateResult, WorkspaceDocument } from '../lib/types';

interface DiagnosticsWorkspaceProps {
  doc: WorkspaceDocument;
  diagnosis: DiagnosisReport | null;
  onClose: () => void;
  onRefreshDiagnosis: () => void;
  onJumpFile: (file: string) => void;
}

const CATEGORY_LABELS: Record<string, string> = {
  all: '전체',
  cbs: 'CBS',
  lua: 'Lua',
  regex: '정규식',
  lore: '로어북',
  assets: '에셋',
  variables: '변수',
};

function useIsMobileViewport(): boolean {
  const [isMobile, setIsMobile] = useState(() =>
    typeof window !== 'undefined' ? window.innerWidth <= 820 : false,
  );
  useEffect(() => {
    const mq = window.matchMedia('(max-width: 820px)');
    const onChange = () => setIsMobile(mq.matches);
    onChange();
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);
  return isMobile;
}

export function DiagnosticsWorkspace({
  doc,
  diagnosis,
  onClose,
  onRefreshDiagnosis,
  onJumpFile,
}: DiagnosticsWorkspaceProps) {
  const isMobile = useIsMobileViewport();
  const [category, setCategory] = useState<string>('all');
  const [mobileTab, setMobileTab] = useState<'findings' | 'vars' | 'simulate'>('findings');
  const [simMessage, setSimMessage] = useState('');
  const [simMode, setSimMode] = useState('editdisplay');
  const [simRunning, setSimRunning] = useState(false);
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);

  const findings = diagnosis?.findings ?? [];
  const filteredFindings = useMemo(
    () => (category === 'all' ? findings : findings.filter((f) => f.section === category)),
    [findings, category],
  );

  const varEntries = useMemo(
    () => Object.entries(diagnosis?.var_references ?? {}).sort((a, b) => a[0].localeCompare(b[0])),
    [diagnosis],
  );

  const runSimulation = async () => {
    setSimRunning(true);
    try {
      const res = await simulateWorkspace(doc.workspace_dir, {
        message: simMessage,
        mode: simMode,
        input_text: doc.first_message || doc.description,
      });
      setSimResult(res);
    } finally {
      setSimRunning(false);
    }
  };

  const renderFindingsList = () => (
    <div className="diag-list-wrap">
      {filteredFindings.length === 0 ? (
        <div className="empty-state">
          {category === 'all'
            ? '발견된 정적 오류나 경고가 없습니다.'
            : '선택한 분류에 해당하는 진단 항목이 없습니다.'}
        </div>
      ) : (
        filteredFindings.map((f, idx) => (
          <button
            key={`${f.file}-${f.line}-${f.code}-${idx}`}
            type="button"
            className="diag-item"
            onClick={() => onJumpFile(f.file)}
          >
            <div className="diag-head">
              <span className={f.severity === 'error' ? 'diag-sev-error' : 'diag-sev-warning'}>
                {f.severity === 'error' ? '오류' : '경고'} / {f.code}
              </span>
              <span className="diag-file">
                {f.file}:{f.line}
              </span>
            </div>
            <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-primary)' }}>
              {f.message}
            </span>
          </button>
        ))
      )}
    </div>
  );

  const renderVarTable = () => (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
      <h2 style={{ margin: 0, fontSize: 'var(--text-heading)' }}>
        변수 교차 참조 ({varEntries.length})
      </h2>
      {varEntries.length === 0 ? (
        <div className="empty-state" style={{ padding: 20 }}>
          감지된 CBS 또는 Lua 변수 참조가 없습니다.
        </div>
      ) : (
        <table className="plain-table">
          <thead>
            <tr>
              <th>변수 이름</th>
              <th>참조 위치</th>
            </tr>
          </thead>
          <tbody>
            {varEntries.map(([name, locs]) => (
              <tr key={name}>
                <td className="mono-cell">{name}</td>
                <td>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                    {locs.slice(0, 6).map((loc, i) => (
                      <button
                        key={`${loc.file}-${loc.line}-${i}`}
                        type="button"
                        className="var-jump-btn"
                        onClick={() => onJumpFile(loc.file)}
                      >
                        {loc.file}:{loc.line} ({loc.access})
                      </button>
                    ))}
                    {locs.length > 6 && (
                      <span className="var-jump-label">외 {locs.length - 6}건</span>
                    )}
                  </div>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );

  const renderSimulator = () => (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
      <h2 style={{ margin: 0, fontSize: 'var(--text-heading)' }}>로어북 및 정규식 시뮬레이션</h2>
      <div className="field-row">
        <label htmlFor="diag-sim-msg">유저 입력 메시지 (로어북 키워드 테스트)</label>
        <input
          id="diag-sim-msg"
          className="text-input"
          value={simMessage}
          onChange={(e) => setSimMessage(e.target.value)}
          placeholder="예: 고서관 문 앞에 도착했다"
        />
      </div>
      <div className="field-inline">
        <select
          aria-label="정규식 적용 모드"
          className="select-input"
          style={{ maxWidth: 200 }}
          value={simMode}
          onChange={(e) => setSimMode(e.target.value)}
        >
          <option value="editdisplay">화면 표시 (editdisplay)</option>
          <option value="editoutput">AI 출력 (editoutput)</option>
          <option value="editinput">유저 입력 (editinput)</option>
          <option value="editprocess">요청 전처리 (editprocess)</option>
        </select>
        <button type="button" className="btn-primary" disabled={simRunning} onClick={runSimulation}>
          <Play size={14} />
          <span>{simRunning ? '실행 중...' : '시뮬레이션 실행'}</span>
        </button>
      </div>

      {simResult && (
        <>
          <div className="field-row">
            <label>
              활성화된 로어북 ({simResult.active_lore.length}건 / 추정 총{' '}
              {simResult.estimated_tokens} 토큰)
            </label>
            <div className="regex-output">
              {simResult.active_lore.length === 0
                ? '활성화된 로어북이 없습니다.'
                : simResult.active_lore
                    .map((l) => `${l.comment} [${l.reason}] (${l.estimated_tokens} tok)`)
                    .join('\n')}
            </div>
          </div>
          <div className="field-row">
            <label>최종 변환 출력 ({simResult.applied_regex.length}개 정규식 적용)</label>
            <div className="regex-output" style={{ maxHeight: 320, overflowY: 'auto' }}>
              {simResult.after_regex || '(출력 없음)'}
            </div>
          </div>
        </>
      )}
    </div>
  );

  if (isMobile) {
    return (
      <section className="diag-mobile" aria-label="모바일 진단 및 시뮬레이션">
        <div className="diag-mobile-header">
          <button type="button" className="btn-ghost" onClick={onClose}>
            <ArrowLeft size={16} />
            <span>편집으로</span>
          </button>
          <span className="doc-kind-text" style={{ display: 'inline' }}>
            오류 {diagnosis?.error_count ?? 0} / 경고 {diagnosis?.warning_count ?? 0}
          </span>
          <button
            type="button"
            className="icon-mini"
            aria-label="다시 검사"
            onClick={onRefreshDiagnosis}
          >
            <RefreshCw size={15} />
          </button>
        </div>

        <div style={{ padding: '8px 12px', borderBottom: '1px solid var(--hairline)' }}>
          <div className="segmented" role="tablist" style={{ width: '100%' }}>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              style={{ flex: 1 }}
              aria-selected={mobileTab === 'findings'}
              onClick={() => setMobileTab('findings')}
            >
              진단 ({findings.length})
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              style={{ flex: 1 }}
              aria-selected={mobileTab === 'vars'}
              onClick={() => setMobileTab('vars')}
            >
              변수 ({varEntries.length})
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              style={{ flex: 1 }}
              aria-selected={mobileTab === 'simulate'}
              onClick={() => setMobileTab('simulate')}
            >
              시뮬레이션
            </button>
          </div>
        </div>

        <div className="diag-mobile-body">
          {mobileTab === 'findings' && renderFindingsList()}
          {mobileTab === 'vars' && renderVarTable()}
          {mobileTab === 'simulate' && renderSimulator()}
        </div>
      </section>
    );
  }

  return (
    <section className="diag-workspace" aria-label="전체화면 진단 및 시뮬레이션">
      <div className="diag-topbar">
        <div className="header-left">
          <button type="button" className="btn-subtle" onClick={onClose}>
            <ArrowLeft size={15} />
            <span>편집으로 돌아가기</span>
          </button>
          <h2>진단 및 시뮬레이션실</h2>
          <span className="save-state-text">
            오류 {diagnosis?.error_count ?? 0}건 / 경고 {diagnosis?.warning_count ?? 0}건
          </span>
        </div>

        <div className="header-right">
          <div className="segmented" role="tablist" aria-label="진단 분류 필터">
            {Object.entries(CATEGORY_LABELS).map(([key, label]) => (
              <button
                key={key}
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={category === key}
                onClick={() => setCategory(key)}
              >
                {label}
              </button>
            ))}
          </div>
          <button type="button" className="btn-subtle" onClick={onRefreshDiagnosis}>
            <RefreshCw size={15} />
            <span>다시 검사</span>
          </button>
        </div>
      </div>

      <div className="diag-split">
        <div className="diag-col">
          {renderFindingsList()}
          {renderVarTable()}
        </div>
        <div className="diag-col">{renderSimulator()}</div>
      </div>
    </section>
  );
}
