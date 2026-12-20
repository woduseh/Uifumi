import { useEffect, useMemo, useRef, useState } from 'react';
import { simulateSingleRegex } from '../lib/api';
import type { DiagnosticFinding, RegexItem, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { Select } from './Select';

interface RegexRulePaneProps {
  doc: WorkspaceDocument;
  activeRegex: RegexItem;
  diagnostics?: DiagnosticFinding[];
  focusLine?: { line: number; nonce: number } | null;
  onUpdate: (patch: Partial<RegexItem>) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
}

export function RegexRulePane({
  doc,
  activeRegex,
  diagnostics,
  focusLine,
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
  const manifest = doc.manifest;

  const simDoc = useMemo<WorkspaceDocument>(() => {
    const cur = docRef.current;
    if (
      cur.workspace_dir === workspaceDir &&
      cur.manifest === manifest &&
      cur.variables === docVariables &&
      cur.toggles === docToggles
    ) {
      return cur;
    }
    return {
      ...cur,
      workspace_dir: workspaceDir,
      manifest,
      variables: docVariables,
      toggles: docToggles,
    };
  }, [workspaceDir, manifest, docVariables, docToggles]);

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
        <div className="props-grid">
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
            <Select
              id="rx-type"
              value={activeRegex.type}
              options={[
                { value: 'editdisplay', label: '화면 표시 (editdisplay)' },
                { value: 'editoutput', label: 'AI 출력 (editoutput)' },
                { value: 'editinput', label: '유저 입력 (editinput)' },
                { value: 'editprocess', label: '요청 전처리 (editprocess)' },
                { value: 'edittrans', label: '번역 (edittrans)' },
                { value: 'disabled', label: '비활성 (disabled)' },
              ]}
              onChange={(val) => onUpdate({ type: val })}
            />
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
        </div>
        <div className="props-switches">
          <label className="prop-check">
            <input
              type="checkbox"
              checked={activeRegex.able_flag}
              onChange={(e) => onUpdate({ able_flag: e.target.checked })}
            />
            <span>커스텀 플래그 활성</span>
          </label>
        </div>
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
              filePath={activeRegex.file_path}
              varReferences={varReferences}
              diagnostics={diagnostics}
              focusLine={focusLine}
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
