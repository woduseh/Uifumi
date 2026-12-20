import { Play } from 'lucide-react';
import { useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import type {
  DiagnosticFinding,
  LuaTriggerItem,
  SimulateResult,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { Select } from './Select';

export const LUA_EVENTS = [
  { value: 'start', label: '시작 (start)' },
  { value: 'output', label: 'AI 출력 (output)' },
  { value: 'input', label: '유저 입력 (input)' },
  { value: 'display', label: '화면 표시 (display)' },
  { value: 'request', label: '요청 전처리 (request)' },
  { value: 'button', label: '버튼 클릭 (button)' },
  { value: 'form', label: '폼 제출 (form)' },
  { value: 'manual', label: '수동 (manual)' },
  { value: 'editdisplay', label: '표시 가공 (editdisplay)' },
  { value: 'editoutput', label: '출력 가공 (editoutput)' },
  { value: 'editinput', label: '입력 가공 (editinput)' },
  { value: 'editprocess', label: '프롬프트 가공 (editprocess)' },
  { value: 'editrequest', label: '요청 가공 (editrequest)' },
] as const;

interface LuaTriggerPaneProps {
  doc: WorkspaceDocument;
  activeLua: LuaTriggerItem;
  filePath?: string;
  diagnostics?: DiagnosticFinding[];
  focusLine?: { line: number; nonce: number } | null;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile?: (file: string, line?: number) => void;
  onUpdate: (patch: Partial<LuaTriggerItem>) => void;
}

export function LuaTriggerPane({
  doc,
  activeLua,
  filePath,
  diagnostics,
  focusLine,
  varReferences,
  onJumpFile,
  onUpdate,
}: LuaTriggerPaneProps) {
  const [luaTestEvent, setLuaTestEvent] = useState('output');
  const [luaTestMsg, setLuaTestMsg] = useState('');
  const [luaTestBusy, setLuaTestBusy] = useState(false);
  const [luaTestResult, setLuaTestResult] = useState<SimulateResult | null>(null);
  const [luaTestError, setLuaTestError] = useState<string | null>(null);

  const runLuaSandbox = async () => {
    setLuaTestBusy(true);
    setLuaTestError(null);
    try {
      const modeMap: Record<string, string> = {
        display: 'editdisplay',
        editdisplay: 'editdisplay',
        output: 'editoutput',
        editoutput: 'editoutput',
        input: 'editinput',
        editinput: 'editinput',
        request: 'editprocess',
        editprocess: 'editprocess',
        editrequest: 'editprocess',
        start: 'editdisplay',
        button: 'editdisplay',
        form: 'editdisplay',
        manual: 'editdisplay',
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
    } catch (err) {
      setLuaTestError(err instanceof Error ? err.message : String(err));
    } finally {
      setLuaTestBusy(false);
    }
  };

  return (
    <>
      <div className="props-panel">
        <div className="props-grid">
          <div className="field-row">
            <label htmlFor="lua-name">트리거 이름</label>
            <input
              id="lua-name"
              className="text-input"
              value={activeLua.name}
              onChange={(e) => onUpdate({ name: e.target.value })}
            />
          </div>
          <div className="field-row">
            <label htmlFor="lua-event">실행 시점 (Event)</label>
            <Select
              id="lua-event"
              value={activeLua.event}
              options={LUA_EVENTS}
              onChange={(val) => onUpdate({ event: val })}
            />
          </div>
        </div>
        <div className="props-switches">
          <label className="prop-check">
            <input
              type="checkbox"
              checked={activeLua.low_level_access}
              onChange={(e) => onUpdate({ low_level_access: e.target.checked })}
            />
            <span>Low Level Access</span>
          </label>
        </div>
      </div>

      <CodeEditor
        docKey={`${doc.workspace_dir}:lua:${activeLua.id || activeLua.file_path}`}
        value={activeLua.content}
        onChange={(val) => onUpdate({ content: val })}
        language="lua"
        filePath={filePath}
        varReferences={varReferences}
        diagnostics={diagnostics}
        focusLine={focusLine}
        onJumpFile={onJumpFile}
      />

      <div className="lua-tester">
        <div className="field-row">
          <label htmlFor="lua-sim-input">
            샌드박스 Lua 5.4 실행 실험 (현재 편집본 기준 전체 트리거 실행)
          </label>
          <div className="field-inline" style={{ flexWrap: 'wrap' }}>
            <Select
              ariaLabel="Lua 실험 이벤트"
              style={{ width: 'auto', minWidth: 168 }}
              value={luaTestEvent}
              options={LUA_EVENTS}
              onChange={setLuaTestEvent}
            />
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

        {luaTestError && (
          <div className="notice-bar error" role="alert" style={{ borderRadius: 6 }}>
            <span>Lua 실험 오류: {luaTestError}</span>
          </div>
        )}

        {luaTestResult && (
          <div className="field-row">
            <label>실행 결과 {luaTestResult.lua_error ? '(오류 발생)' : '(정상)'}</label>
            <div className="regex-output" style={{ maxHeight: 150, overflowY: 'auto' }}>
              {luaTestResult.lua_error && `[오류] ${luaTestResult.lua_error}\n`}
              {luaTestResult.trigger_traces &&
                luaTestResult.trigger_traces.length > 0 &&
                `${luaTestResult.trigger_traces
                  .map(
                    (t) =>
                      `[${t.executed ? '실행' : '건너뜀'}] ${t.name} (${t.event}): ${t.reason}`,
                  )
                  .join('\n')}\n`}
              {luaTestResult.lua_logs.length > 0 && `${luaTestResult.lua_logs.join('\n')}\n`}
              {`변수: ${JSON.stringify(luaTestResult.resolved_variables)}`}
              {luaTestResult.after_lua && `\n출력: ${luaTestResult.after_lua}`}
            </div>
          </div>
        )}
      </div>
    </>
  );
}
