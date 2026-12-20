import {
  AlertTriangle,
  ArrowLeft,
  CheckCircle2,
  FlaskConical,
  PanelRight,
  PenSquare,
  Play,
  RefreshCw,
  ShieldCheck,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { doctorTarget, renameVariable, runWorkspaceTests, simulateWorkspace } from '../lib/api';
import type {
  DiagnosisReport,
  DiagnosticSeverity,
  RenameScope,
  RoundtripReport,
  SimulateResult,
  TestSuiteReport,
  WorkspaceDocument,
} from '../lib/types';
import { Select } from './Select';

interface DiagnosticsWorkspaceProps {
  doc: WorkspaceDocument;
  diagnosis: DiagnosisReport | null;
  onClose: () => void;
  onSwitchToDock: () => void;
  onRefreshDiagnosis: () => void;
  onFlushSave: () => Promise<boolean>;
  onSyncDocument: (nextDoc?: WorkspaceDocument) => Promise<void>;
  onNotify: (msg: string, isError?: boolean) => void;
  onJumpFile: (file: string, line?: number) => void;
}

const CATEGORY_LABELS: Record<string, string> = {
  all: '전체',
  cbs: 'CBS',
  lua: 'Lua',
  regex: '정규식',
  lore: '로어북',
  assets: '에셋',
  variables: '변수',
  toggles: '토글',
  ui: 'UI/HTML',
  meta: '설정·확장',
};

function matchesDiagnosticCategory(section: string, category: string): boolean {
  if (category === 'all') return true;
  if (category === 'ui') return section === 'ui' || section === 'html';
  if (category === 'meta') {
    return section === 'manifest' || section === 'module';
  }
  return section === category;
}

function severityMeta(sev: DiagnosticSeverity): { label: string; className: string } {
  if (sev === 'error') return { label: '오류', className: 'diag-sev-error' };
  if (sev === 'info') return { label: '정보', className: 'diag-sev-info' };
  return { label: '경고', className: 'diag-sev-warning' };
}

export function DiagnosticsWorkspace({
  doc,
  diagnosis,
  onClose,
  onSwitchToDock,
  onRefreshDiagnosis,
  onFlushSave,
  onSyncDocument,
  onNotify,
  onJumpFile,
}: DiagnosticsWorkspaceProps) {
  const [category, setCategory] = useState<string>('all');
  const [mobileTab, setMobileTab] = useState<'findings' | 'vars' | 'simulate'>('findings');
  const [simMessage, setSimMessage] = useState('');
  const [simMode, setSimMode] = useState('editdisplay');
  const [simRunning, setSimRunning] = useState(false);
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);

  const [doctorBusy, setDoctorBusy] = useState(false);
  const [doctorReport, setDoctorReport] = useState<RoundtripReport | null>(null);

  const [testsBusy, setTestsBusy] = useState(false);
  const [testReport, setTestReport] = useState<TestSuiteReport | null>(null);
  const [showCompiledPrompt, setShowCompiledPrompt] = useState(false);

  const [renamingVar, setRenamingVar] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [renameScope, setRenameScope] = useState<RenameScope>('all');
  const [renameBusy, setRenameBusy] = useState(false);

  const findings = diagnosis?.findings ?? [];
  const filteredFindings = useMemo(
    () => findings.filter((f) => matchesDiagnosticCategory(f.section, category)),
    [findings, category],
  );

  const varEntries = useMemo(
    () => Object.entries(diagnosis?.var_references ?? {}).sort((a, b) => a[0].localeCompare(b[0])),
    [diagnosis],
  );

  const errorCount = diagnosis?.error_count ?? 0;
  const warningCount = diagnosis?.warning_count ?? 0;

  const runSimulation = async () => {
    setSimRunning(true);
    try {
      const useRisupPromptBlocks = doc.kind === 'risup' && doc.prompts.length > 0;
      const res = await simulateWorkspace(
        doc.workspace_dir,
        {
          message: simMessage,
          mode: simMode,
          ...(useRisupPromptBlocks ? {} : { input_text: doc.first_message || doc.description }),
          run_lua: true,
        },
        doc,
      );
      setSimResult(res);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setSimRunning(false);
    }
  };

  const runDoctor = async () => {
    setDoctorBusy(true);
    try {
      const saved = await onFlushSave();
      if (!saved) {
        onNotify('저장되지 않은 변경 또는 외부 충돌을 먼저 해결해 주세요.', true);
        return;
      }
      const rep = await doctorTarget(doc.workspace_dir);
      setDoctorReport(rep);
      if (rep.ok) {
        onNotify(`무손실 왕복 검증 통과 (에셋 ${rep.asset_count}개, 드리프트 0건)`);
      } else {
        onNotify(
          `왕복 드리프트 ${rep.drifts.length}건 / 에셋 불일치 ${rep.asset_mismatches.length}건이 감지되었습니다.`,
          true,
        );
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setDoctorBusy(false);
    }
  };

  const handleRunTests = async () => {
    setTestsBusy(true);
    try {
      const rep = await runWorkspaceTests(doc.workspace_dir, doc);
      setTestReport(rep);
      if (rep.scenario_count === 0) {
        onNotify('.uifumi/tests/*.yaml 시나리오 테스트 파일이 없습니다.');
      } else if (rep.ok) {
        onNotify(`시나리오 테스트 통과 (${rep.passed_scenarios}/${rep.scenario_count})`);
      } else {
        onNotify(`시나리오 테스트 실패 (${rep.failed_scenarios}/${rep.scenario_count} 실패)`, true);
      }
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setTestsBusy(false);
    }
  };

  const handleRenameVar = async (oldName: string) => {
    const next = renameDraft.trim();
    if (!next || next === oldName) {
      setRenamingVar(null);
      return;
    }
    setRenameBusy(true);
    try {
      const saved = await onFlushSave();
      if (!saved) {
        onNotify(
          '미저장 변경 또는 외부 편집 충돌을 먼저 해결한 뒤 변수 이름을 변경해 주세요.',
          true,
        );
        return;
      }
      const rep = await renameVariable(doc.workspace_dir, oldName, next, renameScope);
      await onSyncDocument(rep.document);
      setRenamingVar(null);
      onNotify(
        `변수 '${rep.old_name}' → '${rep.new_name}' 변경 완료 (${rep.occurrences}곳 / ${rep.updated_files.length}개 파일)`,
      );
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setRenameBusy(false);
    }
  };

  return (
    <section className="diag-workspace" aria-label="진단 및 시뮬레이션">
      <div className="diag-topbar">
        <div className="header-left">
          <button type="button" className="btn-ghost" onClick={onClose}>
            <ArrowLeft size={15} />
            <span className="hide-narrow">편집으로</span>
          </button>
          <span className="header-divider" aria-hidden="true" />
          <h2>진단 및 시뮬레이션실</h2>
          <span className="diag-issue-summary">
            {errorCount === 0 && warningCount === 0 ? (
              <span className="diag-sev-ok">발견된 문제 없음</span>
            ) : (
              <>
                <span className={errorCount > 0 ? 'diag-sev-error' : undefined}>
                  오류 {errorCount}건
                </span>
                <span aria-hidden="true">·</span>
                <span className={warningCount > 0 ? 'diag-sev-warning' : undefined}>
                  경고 {warningCount}건
                </span>
              </>
            )}
          </span>
        </div>

        <div className="header-right">
          <button
            type="button"
            className="btn-subtle hide-narrow"
            onClick={onSwitchToDock}
            title="편집 화면 우측 진단 인스펙터로 전환"
          >
            <PanelRight size={14} />
            <span>우측 독</span>
          </button>
          <button
            type="button"
            className="btn-subtle"
            disabled={testsBusy}
            onClick={() => void handleRunTests()}
            title="공방 내 .uifumi/tests/*.yaml 멀티턴 시나리오 테스트 실행"
          >
            <FlaskConical size={15} />
            <span className="hide-narrow">{testsBusy ? '테스트 중...' : '시나리오 테스트'}</span>
          </button>
          <button
            type="button"
            className="btn-subtle"
            disabled={doctorBusy}
            onClick={() => void runDoctor()}
          >
            <ShieldCheck size={15} />
            <span className="hide-narrow">{doctorBusy ? '점검 중...' : '왕복 점검'}</span>
          </button>
          <button type="button" className="btn-subtle" onClick={onRefreshDiagnosis}>
            <RefreshCw size={15} />
            <span className="hide-narrow">다시 검사</span>
          </button>
        </div>
      </div>

      <div className="diag-mobile-tabs">
        <div className="segmented full-width" role="tablist">
          <button
            type="button"
            role="tab"
            className="segmented-item"
            aria-selected={mobileTab === 'findings'}
            onClick={() => setMobileTab('findings')}
          >
            진단 ({findings.length})
          </button>
          <button
            type="button"
            role="tab"
            className="segmented-item"
            aria-selected={mobileTab === 'vars'}
            onClick={() => setMobileTab('vars')}
          >
            변수 ({varEntries.length})
          </button>
          <button
            type="button"
            role="tab"
            className="segmented-item"
            aria-selected={mobileTab === 'simulate'}
            onClick={() => setMobileTab('simulate')}
          >
            시뮬레이션
          </button>
        </div>
      </div>

      <div className="diag-split" data-mobile-tab={mobileTab}>
        <div className="diag-col diag-col-left">
          <div className="diag-panel-findings">
            <div className="diag-filter-bar">
              <div className="diag-section-head">
                <h3>정적 진단 항목 ({filteredFindings.length})</h3>
              </div>
              <div className="diag-filter-scroll">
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
              </div>
            </div>

            {doctorReport && (
              <div
                className="diag-item diag-item-static"
                style={{
                  borderColor: doctorReport.ok ? 'var(--ok)' : 'var(--danger)',
                }}
              >
                <div className="diag-head">
                  <span
                    className={doctorReport.ok ? 'diag-sev-ok' : 'diag-sev-error'}
                    style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}
                  >
                    {doctorReport.ok ? (
                      <>
                        <CheckCircle2 size={15} style={{ flexShrink: 0 }} />
                        <span>
                          무손실 왕복 통과 (에셋 {doctorReport.asset_count}개 · 드리프트 0건)
                        </span>
                      </>
                    ) : (
                      `왕복 드리프트 ${doctorReport.drifts.length}건 · 에셋 불일치 ${doctorReport.asset_mismatches.length}건`
                    )}
                  </span>
                </div>
                {!doctorReport.ok && (
                  <div className="regex-output" style={{ maxHeight: 160, overflowY: 'auto' }}>
                    {doctorReport.drifts
                      .map((d) => `${d.pointer}: ${d.expected} != ${d.actual}`)
                      .concat(doctorReport.asset_mismatches)
                      .join('\n')}
                  </div>
                )}
              </div>
            )}

            {testReport && (
              <div
                className="diag-item diag-item-static"
                style={{
                  borderColor:
                    testReport.scenario_count === 0
                      ? 'var(--hairline-strong)'
                      : testReport.ok
                        ? 'var(--ok)'
                        : 'var(--danger)',
                }}
              >
                <div className="diag-head">
                  <span
                    className={
                      testReport.scenario_count === 0
                        ? 'var-jump-label'
                        : testReport.ok
                          ? 'diag-sev-ok'
                          : 'diag-sev-error'
                    }
                    style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}
                  >
                    <FlaskConical size={15} style={{ flexShrink: 0 }} />
                    {testReport.scenario_count === 0 ? (
                      <span>등록된 시나리오 테스트 없음 (.uifumi/tests/*.yaml)</span>
                    ) : testReport.ok ? (
                      <span>
                        시나리오 테스트 통과 ({testReport.passed_scenarios}/
                        {testReport.scenario_count} · 파일 {testReport.suite_files.length}개)
                      </span>
                    ) : (
                      <span>
                        시나리오 테스트 실패 ({testReport.failed_scenarios}/
                        {testReport.scenario_count} 실패)
                      </span>
                    )}
                  </span>
                </div>
                {testReport.scenario_count === 0 ? (
                  <div
                    className="regex-output"
                    style={{ fontSize: '0.75rem', whiteSpace: 'pre-wrap' }}
                  >
                    {
                      '공방 폴더에 .uifumi/tests/smoke.yaml 파일을 추가하면 멀티턴 변수·로어북·프롬프트 단언을 자동 검증합니다.\n예: scenarios: [{ name: "basic", turns: [{ user: "안녕", expect: { no_unexpanded_cbs: true } }] }]'
                    }
                  </div>
                ) : (
                  <div className="regex-output" style={{ maxHeight: 200, overflowY: 'auto' }}>
                    {testReport.scenarios
                      .map((sc) => {
                        const head = `${sc.ok ? '[PASS]' : '[FAIL]'} ${sc.name} (${sc.suite_file}) — 턴 ${sc.passed_turns}/${sc.turn_count}`;
                        if (sc.ok) return head;
                        const detail = sc.turns
                          .filter((t) => !t.ok)
                          .map(
                            (t) =>
                              `  Turn ${t.turn_index}${t.name ? ` (${t.name})` : ''}: ${t.failures.join(' / ')}`,
                          )
                          .join('\n');
                        return `${head}\n${detail}`;
                      })
                      .join('\n')}
                  </div>
                )}
              </div>
            )}

            <div className="diag-list-wrap">
              {filteredFindings.length === 0 ? (
                <div className="empty-state">
                  <CheckCircle2 size={22} className="empty-state-ok" aria-hidden="true" />
                  <span>
                    {category === 'all'
                      ? '발견된 정적 오류나 경고가 없습니다.'
                      : '선택한 분류에 해당하는 진단 항목이 없습니다.'}
                  </span>
                </div>
              ) : (
                filteredFindings.map((f, idx) => {
                  const sev = severityMeta(f.severity);
                  return (
                    <button
                      key={`${f.file}-${f.line}-${f.code}-${idx}`}
                      type="button"
                      className="diag-item"
                      onClick={() => onJumpFile(f.file, f.line)}
                    >
                      <div className="diag-head">
                        <span className={sev.className}>
                          {sev.label} · {f.code}
                        </span>
                        <span className="diag-file">
                          {f.file}:{f.line}
                        </span>
                      </div>
                      <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-primary)' }}>
                        {f.message}
                      </span>
                    </button>
                  );
                })
              )}
            </div>
          </div>

          <div className="diag-panel-vars">
            <div className="diag-section-head">
              <h3>변수 교차 참조 및 이름 변경 ({varEntries.length})</h3>
              <Select
                ariaLabel="변수 이름 변경 범위"
                style={{ width: 'auto', minWidth: 136 }}
                value={renameScope}
                options={[
                  { value: 'all', label: '전체 범위 (all)' },
                  { value: 'chat', label: '영구 변수 (chat)' },
                  { value: 'temp', label: '임시 변수 (temp)' },
                  { value: 'toggle', label: '토글 (toggle)' },
                ]}
                onChange={(val) => setRenameScope(val as RenameScope)}
              />
            </div>
            {varEntries.length === 0 ? (
              <div className="diag-list-wrap">
                <div className="empty-state" style={{ padding: 24 }}>
                  감지된 CBS 또는 Lua 변수 참조가 없습니다.
                </div>
              </div>
            ) : (
              <div className="diag-list-wrap">
                <table className="plain-table">
                  <thead>
                    <tr>
                      <th>변수 이름</th>
                      <th>참조 위치</th>
                      <th style={{ width: 92 }}>작업</th>
                    </tr>
                  </thead>
                  <tbody>
                    {varEntries.map(([name, locs]) => (
                      <tr key={name}>
                        <td className="mono-cell">
                          {renamingVar === name ? (
                            <div className="field-inline" style={{ gap: 6 }}>
                              <input
                                aria-label={`${name} 새 변수 이름`}
                                className="text-input mono"
                                style={{ height: 30, width: 124 }}
                                value={renameDraft}
                                onChange={(e) => setRenameDraft(e.target.value)}
                                onKeyDown={(e) => {
                                  if (e.key === 'Enter') {
                                    e.preventDefault();
                                    void handleRenameVar(name);
                                  } else if (e.key === 'Escape') {
                                    setRenamingVar(null);
                                  }
                                }}
                              />
                              <button
                                type="button"
                                className="btn-primary btn-compact"
                                disabled={renameBusy}
                                onClick={() => void handleRenameVar(name)}
                              >
                                적용
                              </button>
                            </div>
                          ) : (
                            name
                          )}
                        </td>
                        <td>
                          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                            {locs.slice(0, 6).map((loc, i) => (
                              <button
                                key={`${loc.file}-${loc.line}-${i}`}
                                type="button"
                                className="var-jump-btn"
                                onClick={() => onJumpFile(loc.file, loc.line)}
                              >
                                {loc.file}:{loc.line} ({loc.access})
                              </button>
                            ))}
                            {locs.length > 6 && (
                              <span className="var-jump-label">외 {locs.length - 6}건</span>
                            )}
                          </div>
                        </td>
                        <td>
                          {renamingVar === name ? (
                            <button
                              type="button"
                              className="btn-ghost btn-compact"
                              onClick={() => setRenamingVar(null)}
                            >
                              취소
                            </button>
                          ) : (
                            <button
                              type="button"
                              className="btn-ghost btn-compact"
                              title={`공방 전체에서 '${name}' 변수 이름 일괄 변경`}
                              onClick={() => {
                                setRenamingVar(name);
                                setRenameDraft(name);
                              }}
                            >
                              <PenSquare size={13} />
                              <span>변경</span>
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>

        <div className="diag-col diag-col-right">
          <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
            <div className="diag-section-head">
              <h3>Lua · 로어북 · 2-Pass CBS · 정규식 시뮬레이션</h3>
            </div>
            <div className="field-row">
              <label htmlFor="diag-sim-msg">유저 입력 메시지 (로어북 키워드·Lua 입력 테스트)</label>
              <input
                id="diag-sim-msg"
                className="text-input"
                value={simMessage}
                onChange={(e) => setSimMessage(e.target.value)}
                placeholder="예: 고서관 문 앞에 도착했다"
              />
            </div>
            <div className="field-inline" style={{ flexWrap: 'wrap' }}>
              <Select
                ariaLabel="정규식 적용 모드"
                style={{ maxWidth: 224 }}
                value={simMode}
                options={[
                  { value: 'editdisplay', label: '화면 표시 (editdisplay)' },
                  { value: 'editoutput', label: 'AI 출력 (editoutput)' },
                  { value: 'editinput', label: '유저 입력 (editinput)' },
                  { value: 'editprocess', label: '요청 전처리 (editprocess)' },
                  { value: 'edittrans', label: '번역 후처리 (edittrans)' },
                ]}
                onChange={setSimMode}
              />
              <button
                type="button"
                className="btn-primary"
                disabled={simRunning}
                onClick={runSimulation}
              >
                <Play size={14} />
                <span>{simRunning ? '실행 중...' : '시뮬레이션 실행'}</span>
              </button>
            </div>

            {simResult && (
              <>
                {(simResult.lua_error || simResult.lua_logs.length > 0) && (
                  <div className="field-row">
                    <label>샌드박스 Lua 실행 로그</label>
                    <div className="regex-output">
                      {simResult.lua_error && `[오류] ${simResult.lua_error}\n`}
                      {simResult.lua_logs.join('\n')}
                    </div>
                  </div>
                )}
                {simResult.trigger_traces && simResult.trigger_traces.length > 0 && (
                  <div className="field-row">
                    <label>트리거 실행 추적 ({simResult.trigger_traces.length}건)</label>
                    <div className="regex-output">
                      {simResult.trigger_traces
                        .map(
                          (t) =>
                            `[${t.executed ? '실행' : '건너뜀'}] ${t.name} (${t.event}): ${t.reason}`,
                        )
                        .join('\n')}
                    </div>
                  </div>
                )}
                {simResult.prompt_blocks && simResult.prompt_blocks.length > 0 && (
                  <div className="field-row">
                    <label>
                      프롬프트 블록 시뮬레이션 (
                      {simResult.prompt_blocks.filter((b) => b.active).length}/
                      {simResult.prompt_blocks.length} 활성 · 추정 총 {simResult.estimated_tokens}{' '}
                      토큰)
                    </label>
                    <div className="diag-list-wrap" style={{ maxHeight: 260, overflowY: 'auto' }}>
                      {simResult.prompt_blocks.map((block) => (
                        <button
                          key={block.id || block.file_path}
                          type="button"
                          className="diag-item"
                          style={{ opacity: block.active ? 1 : 0.55 }}
                          onClick={() => block.file_path && onJumpFile(block.file_path, 1)}
                        >
                          <div className="diag-head">
                            <span className={block.active ? 'diag-sev-ok' : 'var-jump-label'}>
                              {block.active ? '활성' : '비활성'} ·{' '}
                              {block.name || block.id || block.type}
                              {block.role ? ` (${block.role})` : ''}
                            </span>
                            <span className="diag-file">
                              {block.type} · {block.estimated_tokens} tok
                            </span>
                          </div>
                          {block.rendered_text && (
                            <span
                              style={{
                                fontSize: 'var(--text-sm)',
                                color: 'var(--ink-secondary)',
                                whiteSpace: 'pre-wrap',
                                display: '-webkit-box',
                                WebkitLineClamp: 3,
                                WebkitBoxOrient: 'vertical',
                                overflow: 'hidden',
                              }}
                            >
                              {block.rendered_text}
                            </span>
                          )}
                        </button>
                      ))}
                    </div>
                  </div>
                )}
                <div className="field-row">
                  <label>
                    활성화된 로어북 ({simResult.active_lore.length}건 · 추정 총{' '}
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
                  <label>
                    최종 변환 출력 ({simResult.applied_regex.length}개 정규식 + 2-Pass CBS)
                  </label>
                  <div className="regex-output" style={{ maxHeight: 320, overflowY: 'auto' }}>
                    {simResult.after_regex || '(출력 없음)'}
                  </div>
                </div>
                {simResult.unexpanded_cbs && simResult.unexpanded_cbs.length > 0 && (
                  <div className="field-row">
                    <label
                      className="diag-sev-warning"
                      style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}
                    >
                      <AlertTriangle size={14} />
                      <span>미치환 CBS 감지 ({simResult.unexpanded_cbs.length}건)</span>
                    </label>
                    <div className="regex-output">{simResult.unexpanded_cbs.join('\n')}</div>
                  </div>
                )}
                {simResult.compiled_messages && simResult.compiled_messages.length > 0 && (
                  <div className="field-row">
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 8,
                      }}
                    >
                      <label>조립된 프롬프트 메시지 ({simResult.compiled_messages.length}건)</label>
                      <button
                        type="button"
                        className="btn-ghost btn-compact"
                        onClick={() => setShowCompiledPrompt((prev) => !prev)}
                      >
                        {showCompiledPrompt ? '접기' : '펼쳐보기'}
                      </button>
                    </div>
                    {showCompiledPrompt && (
                      <div className="regex-output" style={{ maxHeight: 260, overflowY: 'auto' }}>
                        {simResult.compiled_messages
                          .map(
                            (m) =>
                              `[${m.role} · ${m.source} · ${m.estimated_tokens} tok]\n${m.content}`,
                          )
                          .join('\n\n---\n\n')}
                      </div>
                    )}
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      </div>
    </section>
  );
}
