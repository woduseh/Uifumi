import { useEffect, useMemo, useRef, useState } from 'react';
import { simulateSingleRegex } from '../lib/api';
import type { RegexItem, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';

interface RegexRulePaneProps {
  doc: WorkspaceDocument;
  activeRegex: RegexItem;
  onUpdate: (patch: Partial<RegexItem>) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

export function RegexRulePane({
  doc,
  activeRegex,
  onUpdate,
  varReferences,
  onJumpFile,
}: RegexRulePaneProps) {
  const [testInput, setTestInput] = useState('');
  const [regexTestResult, setRegexTestResult] = useState('');
  const docRef = useRef(doc);
  docRef.current = doc;

  const workspaceDir = doc.workspace_dir;
  const docVariables = doc.variables;
  const docToggles = doc.toggles;
  const charName = doc.manifest.name;

  const simDoc = useMemo<WorkspaceDocument>(
    () => ({
      ...docRef.current,
      workspace_dir: workspaceDir,
      manifest: { ...docRef.current.manifest, name: charName },
      variables: docVariables,
      toggles: docToggles,
    }),
    [workspaceDir, charName, docVariables, docToggles],
  );

  useEffect(() => {
    if (!testInput) {
      setRegexTestResult('');
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void simulateSingleRegex(simDoc.workspace_dir, activeRegex, testInput, 'User', simDoc)
        .then((res) => {
          if (!cancelled) setRegexTestResult(res.output);
        })
        .catch((err) => {
          if (!cancelled) {
            setRegexTestResult(err instanceof Error ? err.message : String(err));
          }
        });
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [simDoc, activeRegex, testInput]);

  const stableKey = activeRegex.id || activeRegex.file_path;

  return (
    <>
      <div className="props-panel">
        <div className="field-row">
          <label htmlFor="rx-comment">규칙 이름</label>
          <input
            id="rx-comment"
            className="text-input"
            value={activeRegex.comment}
            onChange={(e) => onUpdate({ comment: e.target.value })}
          />
        </div>
        <div className="field-row">
          <label htmlFor="rx-type">적용 시점</label>
          <select
            id="rx-type"
            className="select-input"
            value={activeRegex.type}
            onChange={(e) => onUpdate({ type: e.target.value })}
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
            onChange={(e) => onUpdate({ flag: e.target.value })}
            placeholder="예: gs"
          />
        </div>
        <label className="prop-check">
          <input
            type="checkbox"
            checked={activeRegex.able_flag}
            onChange={(e) => onUpdate({ able_flag: e.target.checked })}
          />
          <span>커스텀 플래그 활성</span>
        </label>
      </div>

      <div className="sheet-scroll" style={{ padding: '14px 18px' }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <div className="field-row">
            <label>찾을 정규식 패턴 (IN)</label>
            <CodeEditor
              docKey={`${doc.workspace_dir}:rx-in:${stableKey}`}
              value={activeRegex.in}
              onChange={(val) => onUpdate({ in: val })}
              language="plain"
              bordered
            />
          </div>
          <div className="field-row">
            <label>치환할 결과 템플릿 (OUT · 2-Pass CBS 지원)</label>
            <CodeEditor
              docKey={`${doc.workspace_dir}:rx-out:${stableKey}`}
              value={activeRegex.out}
              onChange={(val) => onUpdate({ out: val })}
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
          <label htmlFor="rx-test-in">실시간 정규식 + 2-Pass CBS 테스트 입력 (fancy-regex)</label>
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
  );
}
