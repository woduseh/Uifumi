import { ArrowDown, ArrowUp, GripVertical, Maximize2, Plus, Trash2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { useResizablePane } from '../hooks/useResizablePane';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import { remapSelectedIndex, reorderList } from '../lib/reorder';
import type { DiagnosticFinding, FocusRequest, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { ResizeHandle } from './ResizeHandle';

interface GreetingsStudioProps {
  doc: WorkspaceDocument;
  selectedIdx: number;
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onSelectIdx: (idx: number) => void;
  onOpenFullscreenPreview: (idx: number) => void;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
  onNotifyUndo?: (text: string, onUndo: () => void) => void;
}

export function GreetingsStudio({
  doc,
  selectedIdx,
  focusRequest,
  findings,
  onSelectIdx,
  onOpenFullscreenPreview,
  onChange,
  varReferences,
  onJumpFile,
  onNotifyUndo,
}: GreetingsStudioProps) {
  const safeIdx = selectedIdx >= 0 && selectedIdx < doc.greetings.length ? selectedIdx : -1;
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [dropTarget, setDropTarget] = useState<{ index: number; pos: 'before' | 'after' } | null>(
    null,
  );

  const masterPane = useResizablePane({
    storageKey: 'uifumi.pane.master.v1',
    defaultWidth: 296,
    minWidth: 220,
    maxWidth: 440,
    direction: 'right',
  });

  const addGreeting = () => {
    const nextIdx = doc.greetings.length;
    const item = {
      id: `g_${crypto.randomUUID().slice(0, 8)}`,
      file_path: '',
      title: `대체 인사말 ${nextIdx + 1}`,
      content: '',
    };
    onChange((prev) => ({
      ...prev,
      greetings: [...prev.greetings, item],
    }));
    onSelectIdx(nextIdx);
  };

  const moveGreeting = (idx: number, delta: -1 | 1) => {
    const target = idx + delta;
    if (target < 0 || target >= doc.greetings.length) return;
    onChange((prev) => {
      const copy = [...prev.greetings];
      const [item] = copy.splice(idx, 1);
      copy.splice(target, 0, item);
      return { ...prev, greetings: copy };
    });
    if (safeIdx === idx) onSelectIdx(target);
    else if (safeIdx === target) onSelectIdx(idx);
  };

  const handleDropGreeting = (targetIndex: number, pos: 'before' | 'after') => {
    if (dragIdx === null || dragIdx === targetIndex) {
      setDragIdx(null);
      setDropTarget(null);
      return;
    }
    const { next, insertedIndex } = reorderList(doc.greetings, dragIdx, targetIndex, pos);
    onChange((prev) => ({ ...prev, greetings: next }));
    if (safeIdx >= 0) {
      onSelectIdx(remapSelectedIndex(safeIdx, dragIdx, insertedIndex));
    }
    setDragIdx(null);
    setDropTarget(null);
  };

  const removeGreeting = (idx: number) => {
    const removed = doc.greetings[idx];
    if (!removed) return;
    const nextLen = doc.greetings.length - 1;
    onChange((prev) => ({
      ...prev,
      greetings: prev.greetings.filter((_, i) => i !== idx),
    }));
    if (safeIdx === idx) {
      onSelectIdx(nextLen > 0 ? Math.min(idx, nextLen - 1) : -1);
    } else if (safeIdx > idx) {
      onSelectIdx(safeIdx - 1);
    }
    const label = removed.title || `인사말 #${idx + 2}`;
    onNotifyUndo?.(`'${label}'을(를) 삭제했습니다.`, () => {
      onChange((prev) => {
        const copy = [...prev.greetings];
        copy.splice(Math.min(idx, copy.length), 0, removed);
        return { ...prev, greetings: copy };
      });
      onSelectIdx(idx);
    });
  };

  const activeAlt = safeIdx >= 0 ? doc.greetings[safeIdx] : null;
  const activeFile = activeAlt ? activeAlt.file_path : 'first-message.md';
  const editorKey = activeAlt
    ? `${doc.workspace_dir}:greeting:${activeAlt.id || activeAlt.file_path}`
    : `${doc.workspace_dir}:first-message`;

  const activeDiags = useMemo(
    () => filterFindingsForFile(findings, activeFile),
    [findings, activeFile],
  );

  const activeFocusLine =
    focusRequest?.file === activeFile && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

  return (
    <div className="master-detail">
      <div className="master-list" style={{ width: masterPane.width }}>
        <div className="master-toolbar">
          <button
            type="button"
            className="btn-subtle"
            style={{ width: '100%' }}
            onClick={addGreeting}
          >
            <Plus size={15} />
            <span>대체 인사말 추가</span>
          </button>
        </div>

        <div className="master-items">
          <button
            type="button"
            className={`list-item${safeIdx === -1 ? ' selected' : ''}`}
            onClick={() => onSelectIdx(-1)}
          >
            <div className="list-item-main">
              <span className="list-item-title">첫 메시지 (기본)</span>
              <span className="list-item-sub">first-message.md</span>
            </div>
          </button>

          {doc.greetings.map((g, idx) => {
            const dropClass =
              dropTarget?.index === idx
                ? dropTarget.pos === 'before'
                  ? ' drop-before'
                  : ' drop-after'
                : '';
            return (
              <div
                key={g.id || g.file_path || `greeting-${idx}`}
                draggable
                className={`list-item${safeIdx === idx ? ' selected' : ''}${dragIdx === idx ? ' dragging' : ''}${dropClass}`}
                onClick={() => onSelectIdx(idx)}
                onDragStart={(e) => {
                  setDragIdx(idx);
                  e.dataTransfer.effectAllowed = 'move';
                  e.dataTransfer.setData('text/plain', String(idx));
                }}
                onDragOver={(e) => {
                  if (dragIdx === null || dragIdx === idx) return;
                  e.preventDefault();
                  const rect = e.currentTarget.getBoundingClientRect();
                  const pos = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
                  setDropTarget({ index: idx, pos });
                }}
                onDragLeave={() => {
                  if (dropTarget?.index === idx) setDropTarget(null);
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  if (dropTarget) handleDropGreeting(dropTarget.index, dropTarget.pos);
                }}
                onDragEnd={() => {
                  setDragIdx(null);
                  setDropTarget(null);
                }}
              >
                <GripVertical size={13} className="drag-grip" aria-hidden="true" />
                <button
                  type="button"
                  className="list-item-main"
                  aria-current={safeIdx === idx ? 'true' : undefined}
                  onClick={(e) => {
                    e.stopPropagation();
                    onSelectIdx(idx);
                  }}
                >
                  <span className="list-item-title">
                    {g.title?.trim() || `대체 인사말 ${idx + 1}`}
                  </span>
                  <span className="list-item-sub">
                    {g.content.trim().slice(0, 44) || '내용이 비어 있습니다'}
                  </span>
                </button>
                <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="위로 이동"
                    disabled={idx === 0}
                    onClick={() => moveGreeting(idx, -1)}
                  >
                    <ArrowUp size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="아래로 이동"
                    disabled={idx === doc.greetings.length - 1}
                    onClick={() => moveGreeting(idx, 1)}
                  >
                    <ArrowDown size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini danger"
                    aria-label="삭제"
                    onClick={() => removeGreeting(idx)}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>

      <ResizeHandle label="인사말 목록 폭 조절" {...masterPane.handleProps} />

      <div className="detail-pane">
        <div className="detail-header">
          <div className="detail-header-title">
            <h2>
              {activeAlt ? activeAlt.title?.trim() || `대체 인사말 ${safeIdx + 1}` : '첫 메시지'}
            </h2>
            <span className="field-filename">
              {activeAlt
                ? activeAlt.file_path || `greetings/${String(safeIdx + 1).padStart(3, '0')}.md`
                : 'first-message.md'}
            </span>
          </div>
          <button
            type="button"
            className="btn-subtle"
            onClick={() => onOpenFullscreenPreview(safeIdx)}
            title="현재 인사말을 전체화면으로 미리보기 (F5)"
          >
            <Maximize2 size={14} />
            <span>화면 크게 보기</span>
          </button>
        </div>

        {activeAlt && (
          <div className="props-panel">
            <div className="field-row">
              <label htmlFor="greeting-title-input">
                인사말 제목 (선택 · greetings/_order.yaml)
              </label>
              <input
                id="greeting-title-input"
                className="text-input"
                value={activeAlt.title ?? ''}
                placeholder={`대체 인사말 ${safeIdx + 1}`}
                onChange={(e) => {
                  const targetId = activeAlt.id;
                  const nextTitle = e.target.value;
                  onChange((prev) => ({
                    ...prev,
                    greetings: prev.greetings.map((item, i) =>
                      (targetId ? item.id === targetId : i === safeIdx)
                        ? { ...item, title: nextTitle }
                        : item,
                    ),
                  }));
                }}
              />
            </div>
          </div>
        )}

        <CodeEditor
          docKey={editorKey}
          value={activeAlt ? activeAlt.content : doc.first_message}
          onChange={(val) => {
            if (activeAlt) {
              const targetId = activeAlt.id;
              onChange((prev) => ({
                ...prev,
                greetings: prev.greetings.map((item, i) =>
                  (targetId ? item.id === targetId : i === safeIdx)
                    ? { ...item, content: val }
                    : item,
                ),
              }));
            } else {
              onChange((prev) => ({ ...prev, first_message: val }));
            }
          }}
          prose
          filePath={
            activeAlt
              ? activeAlt.file_path || `greetings/${String(safeIdx + 1).padStart(3, '0')}.md`
              : 'first-message.md'
          }
          varReferences={varReferences}
          diagnostics={activeDiags}
          focusLine={activeFocusLine}
          onJumpFile={onJumpFile}
        />
      </div>
    </div>
  );
}
