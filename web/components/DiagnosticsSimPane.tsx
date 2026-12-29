import { AlertTriangle, Play, Plus, RotateCcw, SlidersHorizontal, Trash2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import { parseDefaultVars, parseToggleLines } from '../lib/toggle-model';
import type {
  DiagnosisReport,
  SimChatMessage,
  SimulateRequest,
  SimulateResult,
  WorkspaceDocument,
} from '../lib/types';
import { LUA_EVENTS } from './LuaTriggerPane';
import { Select } from './Select';

interface DiagnosticsSimPaneProps {
  doc: WorkspaceDocument;
  diagnosis: DiagnosisReport | null;
  onNotify: (msg: string, isError?: boolean) => void;
  onJumpFile: (file: string, line?: number) => void;
}

type OutputStage = 'after_regex' | 'after_cbs' | 'after_lua' | 'before_text';

const OUTPUT_STAGES: { value: OutputStage; label: string }[] = [
  { value: 'after_regex', label: '최종 (정규식 후)' },
  { value: 'after_cbs', label: 'CBS 후' },
  { value: 'after_lua', label: 'Lua 후' },
  { value: 'before_text', label: '원문' },
];

export function DiagnosticsSimPane({
  doc,
  diagnosis,
  onNotify,
  onJumpFile,
}: DiagnosticsSimPaneProps) {
  const [simMessage, setSimMessage] = useState('');
  const [simMode, setSimMode] = useState('editdisplay');
  const [simRunLua, setSimRunLua] = useState(true);
  const [simLuaEvent, setSimLuaEvent] = useState('');
  const [simTarget, setSimTarget] = useState('default');
  const [simInputText, setSimInputText] = useState('');
  const [simPromptId, setSimPromptId] = useState('');

  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [userName, setUserName] = useState('User');
  const [scanDepth, setScanDepth] = useState('');
  const [enableRecursion, setEnableRecursion] = useState(false);
  const [seedDraft, setSeedDraft] = useState('');
  const [llmMock, setLlmMock] = useState('');
  const [personaPrompt, setPersonaPrompt] = useState('');
  const [authorNote, setAuthorNote] = useState('');
  const [chatHistory, setChatHistory] = useState<SimChatMessage[]>([]);
  const [varOverrides, setVarOverrides] = useState<Record<string, string>>({});
  const [toggleOverrides, setToggleOverrides] = useState<Record<string, string>>({});
  const [newVarName, setNewVarName] = useState('');

  const [simRunning, setSimRunning] = useState(false);
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);
  const [outputStage, setOutputStage] = useState<OutputStage>('after_regex');
  const [showCompiledPrompt, setShowCompiledPrompt] = useState(false);
  const [showResolvedVars, setShowResolvedVars] = useState(false);

  const baseVars = useMemo(() => {
    const defaults = parseDefaultVars(doc.variables);
    for (const key of Object.keys(diagnosis?.var_references ?? {})) {
      if (!(key in defaults)) defaults[key] = '';
    }
    return defaults;
  }, [doc.variables, diagnosis]);

  const toggleItems = useMemo(
    () =>
      parseToggleLines(doc.toggles).filter(
        (t): t is Extract<typeof t, { key: string }> => 'key' in t,
      ),
    [doc.toggles],
  );

  const mergedVars = useMemo(() => ({ ...baseVars, ...varOverrides }), [baseVars, varOverrides]);

  const mergedToggles = useMemo(() => {
    const out: Record<string, string> = {};
    for (const item of toggleItems) {
      out[item.key] = item.type === 'text' || item.type === 'textarea' ? '' : '0';
    }
    return { ...out, ...toggleOverrides };
  }, [toggleItems, toggleOverrides]);

  const varKeys = useMemo(() => Object.keys(mergedVars).sort(), [mergedVars]);

  const activeAdvancedCount = useMemo(() => {
    let count = 0;
    if (userName.trim() && userName.trim() !== 'User') count += 1;
    if (scanDepth.trim()) count += 1;
    if (enableRecursion) count += 1;
    if (seedDraft.trim()) count += 1;
    if (llmMock.trim()) count += 1;
    if (personaPrompt.trim()) count += 1;
    if (authorNote.trim()) count += 1;
    count += chatHistory.filter((m) => m.content.trim().length > 0).length;
    count += Object.keys(varOverrides).length;
    count += Object.keys(toggleOverrides).length;
    return count;
  }, [
    userName,
    scanDepth,
    enableRecursion,
    seedDraft,
    llmMock,
    personaPrompt,
    authorNote,
    chatHistory,
    varOverrides,
    toggleOverrides,
  ]);

  const targetOptions = useMemo(() => {
    if (doc.kind === 'charx') {
      return [
        { value: 'default', label: '첫 메시지 (기본)' },
        ...doc.greetings.map((g, idx) => ({
          value: `greeting:${idx}`,
          label: `대체 인사말 ${idx + 1}${g.title ? ` · ${g.title}` : ''}`,
        })),
        { value: 'custom', label: '직접 원문 입력' },
      ];
    }
    if (doc.kind === 'risum') {
      return [
        { value: 'default', label: '배경 HTML (styles/background.html)' },
        { value: 'custom', label: '직접 원문 입력' },
      ];
    }
    return [
      { value: 'default', label: '프롬프트 블록 전체' },
      { value: 'custom', label: '직접 원문 입력' },
    ];
  }, [doc.kind, doc.greetings]);

  const effectiveTarget = targetOptions.some((o) => o.value === simTarget) ? simTarget : 'default';

  const promptOptions = useMemo(
    () => [
      { value: '', label: '전체 프롬프트 블록' },
      ...doc.prompts.map((p, idx) => ({
        value: p.id || p.file_path || String(idx),
        label: `${p.name || p.type}${p.role ? ` (${p.role})` : ''}`,
      })),
    ],
    [doc.prompts],
  );

  const handleAddVar = () => {
    const key = newVarName.trim();
    if (!key) return;
    setVarOverrides((prev) => ({ ...prev, [key]: prev[key] ?? '' }));
    setNewVarName('');
  };

  const resetAdvanced = () => {
    setUserName('User');
    setScanDepth('');
    setEnableRecursion(false);
    setSeedDraft('');
    setLlmMock('');
    setPersonaPrompt('');
    setAuthorNote('');
    setChatHistory([]);
    setVarOverrides({});
    setToggleOverrides({});
  };

  const runSimulation = async () => {
    setSimRunning(true);
    try {
      const request: Pick<SimulateRequest, 'message' | 'mode'> &
        Partial<Omit<SimulateRequest, 'message' | 'mode'>> = {
        message: simMessage,
        mode: simMode,
        run_lua: simRunLua,
        user_name: userName.trim() || 'User',
      };

      if (simLuaEvent) {
        request.lua_event = simLuaEvent;
      }

      if (effectiveTarget === 'custom') {
        request.input_text = simInputText;
      } else if (doc.kind === 'charx') {
        if (effectiveTarget.startsWith('greeting:')) {
          const idx = Number(effectiveTarget.slice('greeting:'.length));
          if (Number.isInteger(idx) && idx >= 0 && idx < doc.greetings.length) {
            request.greeting_index = idx;
            request.input_text = doc.greetings[idx].content;
          }
        } else {
          request.greeting_index = -1;
          request.input_text = doc.first_message || doc.description;
        }
      } else if (doc.kind === 'risup' && simPromptId) {
        request.prompt_id = simPromptId;
      }

      if (Object.keys(varOverrides).length > 0) {
        request.variables = varOverrides;
      }
      if (Object.keys(toggleOverrides).length > 0) {
        request.toggles = toggleOverrides;
      }

      const parsedDepth = Number.parseInt(scanDepth.trim(), 10);
      if (Number.isFinite(parsedDepth) && parsedDepth > 0) {
        request.scan_depth = parsedDepth;
      }
      if (enableRecursion) {
        request.enable_recursion = true;
      }

      const parsedSeed = Number.parseInt(seedDraft.trim(), 10);
      if (seedDraft.trim() !== '' && Number.isFinite(parsedSeed) && parsedSeed >= 0) {
        request.seed = parsedSeed;
      }
      if (llmMock !== '') {
        request.llm_mock = llmMock;
      }
      if (personaPrompt.trim()) {
        request.persona_prompt = personaPrompt;
      }
      if (authorNote.trim()) {
        request.author_note = authorNote;
      }

      const validHistory = chatHistory.filter((m) => m.content.trim().length > 0);
      if (validHistory.length > 0) {
        request.chat_history = validHistory;
      }

      const res = await simulateWorkspace(doc.workspace_dir, request, doc);
      setSimResult(res);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setSimRunning(false);
    }
  };

  const stageText = simResult ? simResult[outputStage] : '';
  const stageChanged: Record<OutputStage, boolean> = simResult
    ? {
        before_text: false,
        after_lua: simResult.after_lua !== simResult.before_text,
        after_cbs: simResult.after_cbs !== simResult.after_lua,
        after_regex: simResult.after_regex !== simResult.after_cbs,
      }
    : { before_text: false, after_lua: false, after_cbs: false, after_regex: false };

  const resolvedVarEntries = useMemo(
    () =>
      Object.entries(simResult?.resolved_variables ?? {}).sort((a, b) => a[0].localeCompare(b[0])),
    [simResult],
  );

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 16 }}>
      <div className="diag-section-head">
        <h3>Lua · 로어북 · 2-Pass CBS · 정규식 시뮬레이션</h3>
        <button
          type="button"
          className={`btn-ghost btn-compact${advancedOpen ? ' active' : ''}`}
          aria-expanded={advancedOpen}
          onClick={() => setAdvancedOpen((v) => !v)}
        >
          <SlidersHorizontal size={13} />
          <span>고급 조건{activeAdvancedCount > 0 ? ` (${activeAdvancedCount})` : ''}</span>
        </button>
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

      <div className="sim-control-grid">
        <div className="field-row">
          <label htmlFor="diag-sim-mode">정규식 모드</label>
          <Select
            id="diag-sim-mode"
            ariaLabel="정규식 적용 모드"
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
        </div>

        <div className="field-row">
          <label htmlFor="diag-sim-target">변환 대상 원문</label>
          <Select
            id="diag-sim-target"
            ariaLabel="시뮬레이션 대상 원문"
            value={effectiveTarget}
            options={targetOptions}
            onChange={setSimTarget}
          />
        </div>

        {doc.kind === 'risup' && doc.prompts.length > 0 && effectiveTarget !== 'custom' && (
          <div className="field-row">
            <label htmlFor="diag-sim-prompt-id">프롬프트 블록 필터</label>
            <Select
              id="diag-sim-prompt-id"
              ariaLabel="프롬프트 블록 필터"
              value={simPromptId}
              options={promptOptions}
              onChange={setSimPromptId}
            />
          </div>
        )}

        {doc.kind !== 'risup' && (
          <div className="field-row">
            <label htmlFor="diag-sim-lua-event">Lua 이벤트</label>
            <Select
              id="diag-sim-lua-event"
              ariaLabel="Lua 실행 이벤트"
              value={simLuaEvent}
              options={[{ value: '', label: '자동 (모드 기준)' }, ...LUA_EVENTS]}
              onChange={setSimLuaEvent}
            />
          </div>
        )}
      </div>

      {effectiveTarget === 'custom' && (
        <div className="field-row">
          <label htmlFor="diag-sim-input-text">직접 입력 원문 (input_text)</label>
          <textarea
            id="diag-sim-input-text"
            className="text-input mono sim-textarea"
            rows={3}
            value={simInputText}
            onChange={(e) => setSimInputText(e.target.value)}
            placeholder="CBS · 정규식을 적용해 볼 원문 텍스트를 입력하세요"
          />
        </div>
      )}

      {advancedOpen && (
        <div className="sim-advanced-panel" aria-label="고급 시뮬레이션 조건">
          <div className="sim-advanced-head">
            <span className="sim-advanced-title">컨텍스트 · 로어북 · 멀티턴 · 변수/토글</span>
            <button
              type="button"
              className="btn-ghost btn-compact"
              onClick={resetAdvanced}
              disabled={activeAdvancedCount === 0}
            >
              <RotateCcw size={12} />
              <span>초기화</span>
            </button>
          </div>

          <div className="sim-control-grid">
            <div className="field-row">
              <label htmlFor="diag-sim-user">유저 이름 ({'{{user}}'})</label>
              <input
                id="diag-sim-user"
                className="text-input"
                value={userName}
                onChange={(e) => setUserName(e.target.value)}
                placeholder="User"
              />
            </div>
            <div className="field-row">
              <label htmlFor="diag-sim-depth">로어북 스캔 깊이 (scan_depth)</label>
              <input
                id="diag-sim-depth"
                type="number"
                min={1}
                className="text-input mono"
                value={scanDepth}
                onChange={(e) => setScanDepth(e.target.value)}
                placeholder="기본 10"
              />
            </div>
            <div className="field-row">
              <label htmlFor="diag-sim-seed">결정적 시드 (seed)</label>
              <input
                id="diag-sim-seed"
                type="number"
                min={0}
                className="text-input mono"
                value={seedDraft}
                onChange={(e) => setSeedDraft(e.target.value)}
                placeholder="예: 42 (확률·주사위 고정)"
              />
            </div>
            {doc.kind !== 'risup' && (
              <div className="field-row">
                <label htmlFor="diag-sim-llm-mock">Lua LLM 모의 응답 (llm_mock)</label>
                <input
                  id="diag-sim-llm-mock"
                  className="text-input mono"
                  value={llmMock}
                  onChange={(e) => setLlmMock(e.target.value)}
                  placeholder="LLM/axLLM 호출 시 반환할 문자열"
                />
              </div>
            )}
          </div>

          <div className="props-switches">
            <label className="prop-check">
              <input
                type="checkbox"
                checked={enableRecursion}
                onChange={(e) => setEnableRecursion(e.target.checked)}
              />
              <span>로어북 재귀 스캔 활성화 (enable_recursion)</span>
            </label>
          </div>

          <div className="sim-control-grid">
            <div className="field-row">
              <label htmlFor="diag-sim-persona">페르소나 프롬프트 (persona_prompt)</label>
              <textarea
                id="diag-sim-persona"
                className="text-input sim-textarea"
                rows={2}
                value={personaPrompt}
                onChange={(e) => setPersonaPrompt(e.target.value)}
                placeholder="{{persona}} 치환 및 프롬프트 조립용"
              />
            </div>
            <div className="field-row">
              <label htmlFor="diag-sim-author">작가 노트 (author_note)</label>
              <textarea
                id="diag-sim-author"
                className="text-input sim-textarea"
                rows={2}
                value={authorNote}
                onChange={(e) => setAuthorNote(e.target.value)}
                placeholder="작가 노트 슬롯 주입용"
              />
            </div>
          </div>

          <div className="field-row">
            <div className="field-label-row">
              <label>멀티턴 대화 이력 ({chatHistory.length}턴)</label>
              <button
                type="button"
                className="btn-subtle btn-compact"
                onClick={() =>
                  setChatHistory((prev) => [
                    ...prev,
                    { role: prev.length % 2 === 0 ? 'user' : 'char', content: '' },
                  ])
                }
              >
                <Plus size={12} />
                <span>턴 추가</span>
              </button>
            </div>
            {chatHistory.length > 0 && (
              <div className="sim-history-list">
                {chatHistory.map((turn, idx) => (
                  <div key={`turn-${idx}`} className="sim-history-row">
                    <Select
                      ariaLabel={`이력 ${idx + 1} 화자`}
                      style={{ width: 96, flexShrink: 0 }}
                      value={turn.role}
                      options={[
                        { value: 'user', label: 'user' },
                        { value: 'char', label: 'char' },
                      ]}
                      onChange={(role) =>
                        setChatHistory((prev) =>
                          prev.map((item, i) => (i === idx ? { ...item, role } : item)),
                        )
                      }
                    />
                    <input
                      aria-label={`이력 ${idx + 1} 내용`}
                      className="text-input"
                      value={turn.content}
                      onChange={(e) =>
                        setChatHistory((prev) =>
                          prev.map((item, i) =>
                            i === idx ? { ...item, content: e.target.value } : item,
                          ),
                        )
                      }
                      placeholder="이전 대화 메시지"
                    />
                    <button
                      type="button"
                      className="icon-mini danger"
                      aria-label={`이력 ${idx + 1} 삭제`}
                      onClick={() => setChatHistory((prev) => prev.filter((_, i) => i !== idx))}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>

          <div className="field-row">
            <div className="field-label-row">
              <label>변수 · 토글 오버라이드</label>
              <div className="field-inline" style={{ gap: 6 }}>
                <input
                  aria-label="시뮬레이션 변수 추가"
                  className="text-input mono"
                  style={{ width: 136, height: 28 }}
                  value={newVarName}
                  onChange={(e) => setNewVarName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      handleAddVar();
                    }
                  }}
                  placeholder="변수 추가..."
                />
                <button
                  type="button"
                  className="btn-subtle btn-compact"
                  style={{ height: 28 }}
                  onClick={handleAddVar}
                >
                  <Plus size={12} />
                  <span>추가</span>
                </button>
              </div>
            </div>
            {(varKeys.length > 0 || toggleItems.length > 0) && (
              <div className="sim-override-grid">
                {varKeys.map((key) => (
                  <div key={`sim-var-${key}`} className="preview-lab-field">
                    <label htmlFor={`diag-var-${key}`} className="mono-cell">
                      {key}
                    </label>
                    <input
                      id={`diag-var-${key}`}
                      className="text-input"
                      style={{ height: 30 }}
                      value={mergedVars[key] ?? ''}
                      onChange={(e) =>
                        setVarOverrides((prev) => ({ ...prev, [key]: e.target.value }))
                      }
                      placeholder="(비어 있음)"
                    />
                  </div>
                ))}

                {toggleItems.map((item) => (
                  <div key={`sim-tog-${item.key}`} className="preview-lab-field">
                    <label htmlFor={`diag-tog-${item.key}`}>{item.label || item.key}</label>
                    {item.type === 'select' ? (
                      <Select
                        id={`diag-tog-${item.key}`}
                        style={{ height: 30 }}
                        value={mergedToggles[item.key] ?? '0'}
                        options={item.options.map((opt, idx) => ({
                          value: String(idx),
                          label: `${idx}: ${opt}`,
                        }))}
                        onChange={(val) =>
                          setToggleOverrides((prev) => ({ ...prev, [item.key]: val }))
                        }
                      />
                    ) : item.type === 'toggle' ? (
                      <label className="prop-check" style={{ paddingTop: 0, height: 30 }}>
                        <input
                          id={`diag-tog-${item.key}`}
                          type="checkbox"
                          checked={mergedToggles[item.key] === '1'}
                          onChange={(e) =>
                            setToggleOverrides((prev) => ({
                              ...prev,
                              [item.key]: e.target.checked ? '1' : '0',
                            }))
                          }
                        />
                        <span>{mergedToggles[item.key] === '1' ? '켜짐 (1)' : '꺼짐 (0)'}</span>
                      </label>
                    ) : (
                      <input
                        id={`diag-tog-${item.key}`}
                        className="text-input"
                        style={{ height: 30 }}
                        value={mergedToggles[item.key] ?? ''}
                        onChange={(e) =>
                          setToggleOverrides((prev) => ({ ...prev, [item.key]: e.target.value }))
                        }
                      />
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}

      <div className="field-inline" style={{ justifyContent: 'space-between', flexWrap: 'wrap' }}>
        {doc.kind !== 'risup' ? (
          <label className="prop-check">
            <input
              type="checkbox"
              checked={simRunLua}
              onChange={(e) => setSimRunLua(e.target.checked)}
            />
            <span>Lua 트리거 실행</span>
          </label>
        ) : (
          <span />
        )}
        <button
          type="button"
          className="btn-primary"
          disabled={simRunning}
          onClick={() => void runSimulation()}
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
                프롬프트 블록 시뮬레이션 ({simResult.prompt_blocks.filter((b) => b.active).length}/
                {simResult.prompt_blocks.length} 활성 · 추정 총 {simResult.estimated_tokens} 토큰)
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
                        {block.active ? '활성' : '비활성'} · {block.name || block.id || block.type}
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
            <div className="field-label-row" style={{ flexWrap: 'wrap', gap: 6 }}>
              <label>변환 출력 ({simResult.applied_regex.length}개 정규식 + 2-Pass CBS)</label>
              <div className="segmented" role="tablist" aria-label="출력 단계 비교">
                {OUTPUT_STAGES.map((st) => (
                  <button
                    key={st.value}
                    type="button"
                    role="tab"
                    className="segmented-item"
                    style={{ height: 24, padding: '0 8px' }}
                    aria-selected={outputStage === st.value}
                    onClick={() => setOutputStage(st.value)}
                  >
                    {st.label}
                    {stageChanged[st.value] ? ' ·' : ''}
                  </button>
                ))}
              </div>
            </div>
            <div className="regex-output" style={{ maxHeight: 320, overflowY: 'auto' }}>
              {stageText || '(출력 없음)'}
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
          {resolvedVarEntries.length > 0 && (
            <div className="field-row">
              <div className="field-label-row">
                <label>실행 후 변수 상태 ({resolvedVarEntries.length}개)</label>
                <button
                  type="button"
                  className="btn-ghost btn-compact"
                  onClick={() => setShowResolvedVars((v) => !v)}
                >
                  {showResolvedVars ? '접기' : '펼쳐보기'}
                </button>
              </div>
              {showResolvedVars && (
                <div className="regex-output" style={{ maxHeight: 180, overflowY: 'auto' }}>
                  {resolvedVarEntries.map(([k, v]) => `${k}=${v}`).join('\n')}
                </div>
              )}
            </div>
          )}
          {simResult.compiled_messages && simResult.compiled_messages.length > 0 && (
            <div className="field-row">
              <div className="field-label-row">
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
                      (m) => `[${m.role} · ${m.source} · ${m.estimated_tokens} tok]\n${m.content}`,
                    )
                    .join('\n\n---\n\n')}
                </div>
              )}
            </div>
          )}
        </>
      )}
    </div>
  );
}
