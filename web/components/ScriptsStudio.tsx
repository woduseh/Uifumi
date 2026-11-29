import { ArrowDown, ArrowUp, Play, Plus, SplitSquareHorizontal, Trash2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { simulateSingleRegex, simulateWorkspace } from '../lib/api';
import type {
  LuaTriggerItem,
  RegexItem,
  SimulateResult,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { CodeEditor } from './CodeEditor';

interface ScriptsStudioProps {
  doc: WorkspaceDocument;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

const LUA_EVENTS = [
  { value: 'start', label: '시작 (start)' },
  { value: 'output', label: 'AI 출력 (output)' },
  { value: 'input', label: '유저 입력 (input)' },
  { value: 'display', label: '화면 표시 (display)' },
  { value: 'manual', label: '수동 (manual)' },
  { value: 'request', label: '요청 전처리 (request)' },
];

export function ScriptsStudio({ doc, onChange, varReferences, onJumpFile }: ScriptsStudioProps) {
  const hasLua = doc.kind !== 'risup';
  const [subTab, setSubTab] = useState<'regex' | 'lua'>(
    hasLua && doc.lua_triggers.length > 0 ? 'lua' : 'regex',
  );
  const [selectedLua, setSelectedLua] = useState(0);
  const [selectedRegex, setSelectedRegex] = useState(0);
  const [testInput, setTestInput] = useState('');
  const [regexTestResult, setRegexTestResult] = useState('');

  const [luaTestEvent, setLuaTestEvent] = useState('output');
  const [luaTestMsg, setLuaTestMsg] = useState('');
  const [luaTestBusy, setLuaTestBusy] = useState(false);
  const [luaTestResult, setLuaTestResult] = useState<SimulateResult | null>(null);

  const activeLua = doc.lua_triggers[selectedLua] ?? null;
  const activeRegex = doc.regex_scripts[selectedRegex] ?? null;

  useEffect(() => {
    if (subTab !== 'regex' || !activeRegex) {
      setRegexTestResult('');
      return;
    }
    if (!testInput) {
      setRegexTestResult('');
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void simulateSingleRegex(doc.workspace_dir, activeRegex, testInput, 'User', doc)
        .then((res) => {
          if (!cancelled) setRegexTestResult(res.output);
        })
        .catch((err) => {
          if (!cancelled) {
            setRegexTestResult(err instanceof Error ? err.message : String(err));
          }
        });
    }, 150);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [subTab, doc, activeRegex, testInput]);

  const addLuaTrigger = (shareCurrentTrigger: boolean) => {
    onChange((prev) => {
      const uid = crypto.randomUUID().slice(0, 8);
      const current = prev.lua_triggers[selectedLua];
      const triggerId =
        shareCurrentTrigger && current ? current.trigger_id || current.id : `trig_${uid}`;
      const next: LuaTriggerItem = {
        id: `lua_${uid}`,
        file_path: '',
        name: shareCurrentTrigger
          ? `section_${prev.lua_triggers.length + 1}`
          : `trigger_${prev.lua_triggers.length + 1}`,
        event: shareCurrentTrigger && current ? current.event : 'start',
        trigger_id: triggerId,
        low_level_access: shareCurrentTrigger && current ? current.low_level_access : false,
        content: '',
      };
      const lua_triggers = [...prev.lua_triggers, next];
      setSelectedLua(lua_triggers.length - 1);
      return { ...prev, lua_triggers };
    });
  };

  const moveLua = (idx: number, delta: -1 | 1) => {
    const target = idx + delta;
    if (target < 0 || target >= doc.lua_triggers.length) return;
    onChange((prev) => {
      const copy = [...prev.lua_triggers];
      const [moved] = copy.splice(idx, 1);
      copy.splice(target, 0, moved);
      return { ...prev, lua_triggers: copy };
    });
    setSelectedLua(target);
  };

  const updateActiveLua = (patch: Partial<LuaTriggerItem>) => {
    onChange((p) => {
      const target = p.lua_triggers[selectedLua];
      if (!target) return p;
      return {
        ...p,
        lua_triggers: p.lua_triggers.map((item, i) => {
          if (i === selectedLua) return { ...item, ...patch };
          if (
            target.trigger_id &&
            item.trigger_id === target.trigger_id &&
            (patch.event !== undefined || patch.low_level_access !== undefined)
          ) {
            return {
              ...item,
              ...(patch.event !== undefined ? { event: patch.event } : {}),
              ...(patch.low_level_access !== undefined
                ? { low_level_access: patch.low_level_access }
                : {}),
            };
          }
          return item;
        }),
      };
    });
  };

  const runLuaSandbox = async () => {
    setLuaTestBusy(true);
    try {
      const modeMap: Record<string, string> = {
        display: 'editdisplay',
        output: 'editoutput',
        input: 'editinput',
        request: 'editprocess',
        start: 'editdisplay',
      };
      const res = await simulateWorkspace(
        doc.workspace_dir,
        {
          message: luaTestMsg,
          mode: modeMap[luaTestEvent] ?? 'editdisplay',
          input_text: luaTestMsg || doc.first_message,
          run_lua: true,
          lua_event: luaTestEvent,
        },
        doc,
      );
      setLuaTestResult(res);
    } finally {
      setLuaTestBusy(false);
    }
  };

  const addRegex = () => {
    onChange((prev) => {
      const regex_scripts: RegexItem[] = [
        ...prev.regex_scripts,
        {
          id: `rx_${crypto.randomUUID().slice(0, 8)}`,
          file_path: '',
          comment: '새 정규식 규칙',
          type: 'editdisplay',
          flag: 'g',
          able_flag: false,
          in: '',
          out: '',
        },
      ];
      setSelectedRegex(regex_scripts.length - 1);
      return { ...prev, regex_scripts };
    });
  };

  const moveRegex = (idx: number, delta: -1 | 1) => {
    const target = idx + delta;
    if (target < 0 || target >= doc.regex_scripts.length) return;
    onChange((prev) => {
      const copy = [...prev.regex_scripts];
      const [moved] = copy.splice(idx, 1);
      copy.splice(target, 0, moved);
      return { ...prev, regex_scripts: copy };
    });
    setSelectedRegex(target);
  };

  return (
    <div className="master-detail">
      <div className="master-list">
        <div className="master-toolbar">
          {hasLua && (
            <div className="segmented" role="tablist" aria-label="스크립트 종류">
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={subTab === 'lua'}
                onClick={() => setSubTab('lua')}
              >
                Lua ({doc.lua_triggers.length})
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={subTab === 'regex'}
                onClick={() => setSubTab('regex')}
              >
                정규식 ({doc.regex_scripts.length})
              </button>
            </div>
          )}
          {subTab === 'lua' ? (
            <div className="master-toolbar-row">
              <button type="button" className="btn-subtle" onClick={() => addLuaTrigger(false)}>
                <Plus size={15} />
                <span>Lua 트리거</span>
              </button>
              {activeLua && (
                <button
                  type="button"
                  className="btn-ghost"
                  title="현재 트리거에 코드 섹션 분할 추가"
                  onClick={() => addLuaTrigger(true)}
                >
                  <SplitSquareHorizontal size={14} />
                  <span>섹션</span>
                </button>
              )}
            </div>
          ) : (
            <button type="button" className="btn-subtle" onClick={addRegex}>
              <Plus size={15} />
              <span>정규식 추가</span>
            </button>
          )}
        </div>

        <div className="master-items">
          {subTab === 'lua'
            ? doc.lua_triggers.map((sec, idx) => (
                <div
                  key={`${sec.id || sec.name}-${idx}`}
                  className={`list-item${selectedLua === idx ? ' selected' : ''}`}
                  onClick={() => setSelectedLua(idx)}
                >
                  <div className="list-item-main">
                    <span className="list-item-title">{sec.name || '(이름 없음)'}</span>
                    <span className="list-item-sub">
                      {sec.event}
                      {sec.low_level_access ? ' · LLA' : ''} · {sec.content.split('\n').length}줄
                    </span>
                  </div>
                  <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="위로 이동"
                      onClick={() => moveLua(idx, -1)}
                    >
                      <ArrowUp size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="아래로 이동"
                      onClick={() => moveLua(idx, 1)}
                    >
                      <ArrowDown size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="삭제"
                      onClick={() => {
                        onChange((p) => ({
                          ...p,
                          lua_triggers: p.lua_triggers.filter((_, i) => i !== idx),
                        }));
                      }}
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                </div>
              ))
            : doc.regex_scripts.map((rule, idx) => (
                <div
                  key={`${rule.id || rule.comment}-${idx}`}
                  className={`list-item${selectedRegex === idx ? ' selected' : ''}`}
                  onClick={() => setSelectedRegex(idx)}
                >
                  <div className="list-item-main">
                    <span className="list-item-title">{rule.comment || '(이름 없음)'}</span>
                    <span className="list-item-sub">{rule.type}</span>
                  </div>
                  <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="위로 이동"
                      onClick={() => moveRegex(idx, -1)}
                    >
                      <ArrowUp size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="아래로 이동"
                      onClick={() => moveRegex(idx, 1)}
                    >
                      <ArrowDown size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="삭제"
                      onClick={() =>
                        onChange((p) => ({
                          ...p,
                          regex_scripts: p.regex_scripts.filter((_, i) => i !== idx),
                        }))
                      }
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                </div>
              ))}
        </div>
      </div>

      <div className="detail-pane">
        {subTab === 'lua' ? (
          activeLua ? (
            <>
              <div className="props-panel">
                <div className="field-row">
                  <label htmlFor="lua-name">트리거·섹션 이름</label>
                  <input
                    id="lua-name"
                    className="text-input"
                    value={activeLua.name}
                    onChange={(e) => updateActiveLua({ name: e.target.value })}
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="lua-event">실행 시점 (Event)</label>
                  <select
                    id="lua-event"
                    className="select-input"
                    value={activeLua.event}
                    onChange={(e) => updateActiveLua({ event: e.target.value })}
                  >
                    {LUA_EVENTS.map((ev) => (
                      <option key={ev.value} value={ev.value}>
                        {ev.label}
                      </option>
                    ))}
                  </select>
                </div>
                <label className="prop-check">
                  <input
                    type="checkbox"
                    checked={activeLua.low_level_access}
                    onChange={(e) => updateActiveLua({ low_level_access: e.target.checked })}
                  />
                  <span>Low Level Access</span>
                </label>
              </div>
              <CodeEditor
                docKey={`${doc.workspace_dir}:lua:${activeLua.id || selectedLua}`}
                value={activeLua.content}
                onChange={(val) => updateActiveLua({ content: val })}
                language="lua"
              />
              <div className="regex-tester">
                <div className="field-row">
                  <label htmlFor="lua-sim-input">
                    샌드박스 Lua 5.4 실행 실험 (현재 편집본 기준 전체 트리거 실행)
                  </label>
                  <div className="field-inline" style={{ flexWrap: 'wrap' }}>
                    <select
                      aria-label="Lua 실험 이벤트"
                      className="select-input"
                      style={{ width: 'auto', minWidth: 150 }}
                      value={luaTestEvent}
                      onChange={(e) => setLuaTestEvent(e.target.value)}
                    >
                      {LUA_EVENTS.map((ev) => (
                        <option key={ev.value} value={ev.value}>
                          {ev.label}
                        </option>
                      ))}
                    </select>
                    <input
                      id="lua-sim-input"
                      className="text-input mono"
                      style={{ flex: 1, minWidth: 200 }}
                      value={luaTestMsg}
                      onChange={(e) => setLuaTestMsg(e.target.value)}
                      placeholder="테스트 메시지 또는 본문 입력"
                    />
                    <button
                      type="button"
                      className="btn-primary"
                      disabled={luaTestBusy}
                      onClick={() => void runLuaSandbox()}
                    >
                      <Play size={14} />
                      <span>{luaTestBusy ? '실행 중...' : 'Lua 실행'}</span>
                    </button>
                  </div>
                </div>
                {luaTestResult && (
                  <div className="field-row">
                    <label>실행 결과 {luaTestResult.lua_error ? '(오류 발생)' : '(정상)'}</label>
                    <div className="regex-output" style={{ maxHeight: 140, overflowY: 'auto' }}>
                      {luaTestResult.lua_error && `[오류] ${luaTestResult.lua_error}\n`}
                      {luaTestResult.trigger_traces &&
                        luaTestResult.trigger_traces.length > 0 &&
                        `${luaTestResult.trigger_traces
                          .map(
                            (t) =>
                              `[${t.matched ? '실행' : '건너뜀'}] ${t.name} (${t.kind}/${t.event}): ${t.reason}`,
                          )
                          .join('\n')}\n`}
                      {luaTestResult.lua_logs.length > 0 &&
                        `${luaTestResult.lua_logs.join('\n')}\n`}
                      {`변수: ${JSON.stringify(luaTestResult.resolved_variables)}`}
                      {luaTestResult.after_lua && `\n출력: ${luaTestResult.after_lua}`}
                    </div>
                  </div>
                )}
              </div>
            </>
          ) : (
            <div className="empty-state">
              Lua 트리거가 없습니다. 왼쪽에서 새 트리거를 추가해 주세요.
            </div>
          )
        ) : activeRegex ? (
          <>
            <div className="props-panel">
              <div className="field-row">
                <label htmlFor="rx-comment">규칙 이름</label>
                <input
                  id="rx-comment"
                  className="text-input"
                  value={activeRegex.comment}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, comment: e.target.value } : r,
                      ),
                    }))
                  }
                />
              </div>
              <div className="field-row">
                <label htmlFor="rx-type">적용 시점</label>
                <select
                  id="rx-type"
                  className="select-input"
                  value={activeRegex.type}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, type: e.target.value } : r,
                      ),
                    }))
                  }
                >
                  <option value="editdisplay">화면 표시 (editdisplay)</option>
                  <option value="editoutput">AI 출력 (editoutput)</option>
                  <option value="editinput">유저 입력 (editinput)</option>
                  <option value="editprocess">요청 전처리 (editprocess)</option>
                  <option value="edittrans">번역 (edittrans)</option>
                  <option value="disabled">비활성 (disabled)</option>
                </select>
              </div>
              <div className="field-row">
                <label htmlFor="rx-flag">플래그</label>
                <input
                  id="rx-flag"
                  className="text-input mono"
                  value={activeRegex.flag}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, flag: e.target.value } : r,
                      ),
                    }))
                  }
                  placeholder="예: gs"
                />
              </div>
              <label className="prop-check">
                <input
                  type="checkbox"
                  checked={activeRegex.able_flag}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, able_flag: e.target.checked } : r,
                      ),
                    }))
                  }
                />
                <span>커스텀 플래그 활성</span>
              </label>
            </div>

            <div className="sheet-scroll" style={{ padding: '14px 18px' }}>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
                <div className="field-row">
                  <label>찾을 정규식 패턴 (IN)</label>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:rx-in:${activeRegex.id || selectedRegex}`}
                    value={activeRegex.in}
                    onChange={(val) =>
                      onChange((p) => ({
                        ...p,
                        regex_scripts: p.regex_scripts.map((r, i) =>
                          i === selectedRegex ? { ...r, in: val } : r,
                        ),
                      }))
                    }
                    language="plain"
                    bordered
                  />
                </div>
                <div className="field-row">
                  <label>치환할 결과 템플릿 (OUT · 2-Pass CBS 지원)</label>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:rx-out:${activeRegex.id || selectedRegex}`}
                    value={activeRegex.out}
                    onChange={(val) =>
                      onChange((p) => ({
                        ...p,
                        regex_scripts: p.regex_scripts.map((r, i) =>
                          i === selectedRegex ? { ...r, out: val } : r,
                        ),
                      }))
                    }
                    language="html"
                    bordered
                    varReferences={varReferences}
                    onJumpFile={onJumpFile}
                  />
                </div>
              </div>
            </div>

            <div className="regex-tester">
              <div className="field-row">
                <label htmlFor="rx-test-in">
                  실시간 정규식 + 2-Pass CBS 테스트 입력 (fancy-regex)
                </label>
                <input
                  id="rx-test-in"
                  className="text-input mono"
                  value={testInput}
                  onChange={(e) => setTestInput(e.target.value)}
                  placeholder="테스트할 문장을 입력하세요"
                />
              </div>
              <div className="field-row">
                <label>변환 결과</label>
                <div className="regex-output">{regexTestResult || '결과가 여기에 표시됩니다.'}</div>
              </div>
            </div>
          </>
        ) : (
          <div className="empty-state">
            정규식 규칙이 없습니다. 왼쪽에서 새 규칙을 추가해 주세요.
          </div>
        )}
      </div>
    </div>
  );
}
