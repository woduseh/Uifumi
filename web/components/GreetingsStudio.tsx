import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useState } from 'react';
import type { VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';

interface GreetingsStudioProps {
  doc: WorkspaceDocument;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

export function GreetingsStudio({
  doc,
  onChange,
  varReferences,
  onJumpFile,
}: GreetingsStudioProps) {
  const [selectedIdx, setSelectedIdx] = useState<number>(-1);

  const addGreeting = () => {
    onChange((prev) => {
      const nextIndex = prev.greetings.length + 1;
      const greetings = [
        ...prev.greetings,
        {
          file_path: `greetings/${String(nextIndex).padStart(3, '0')}.md`,
          title: `대체 인사말 ${nextIndex}`,
          content: '',
        },
      ];
      setSelectedIdx(greetings.length - 1);
      return { ...prev, greetings };
    });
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
    setSelectedIdx(target);
  };

  const removeGreeting = (idx: number) => {
    onChange((prev) => ({
      ...prev,
      greetings: prev.greetings.filter((_, i) => i !== idx),
    }));
    setSelectedIdx(-1);
  };

  const activeAlt = selectedIdx >= 0 ? doc.greetings[selectedIdx] : null;

  return (
    <div className="master-detail">
      <div className="master-list">
        <div className="master-toolbar">
          <button type="button" className="btn-subtle" onClick={addGreeting}>
            <Plus size={15} />
            <span>대체 인사말 추가</span>
          </button>
        </div>

        <div className="master-items">
          <button
            type="button"
            className={`list-item${selectedIdx === -1 ? ' selected' : ''}`}
            onClick={() => setSelectedIdx(-1)}
          >
            <div className="list-item-main">
              <span className="list-item-title">첫 메시지 (기본)</span>
              <span className="list-item-sub">first-message.md</span>
            </div>
          </button>

          {doc.greetings.map((g, idx) => (
            <div
              key={`${g.file_path}-${idx}`}
              className={`list-item${selectedIdx === idx ? ' selected' : ''}`}
              onClick={() => setSelectedIdx(idx)}
            >
              <div className="list-item-main">
                <span className="list-item-title">대체 인사말 {idx + 1}</span>
                <span className="list-item-sub">
                  {g.content.trim().slice(0, 40) || '내용이 비어 있습니다'}
                </span>
              </div>
              <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                <button
                  type="button"
                  className="icon-mini"
                  aria-label="위로 이동"
                  onClick={() => moveGreeting(idx, -1)}
                >
                  <ArrowUp size={14} />
                </button>
                <button
                  type="button"
                  className="icon-mini"
                  aria-label="아래로 이동"
                  onClick={() => moveGreeting(idx, 1)}
                >
                  <ArrowDown size={14} />
                </button>
                <button
                  type="button"
                  className="icon-mini"
                  aria-label="삭제"
                  onClick={() => removeGreeting(idx)}
                >
                  <Trash2 size={14} />
                </button>
              </div>
            </div>
          ))}
        </div>
      </div>

      <div className="detail-pane">
        <div className="detail-header">
          <h2>{activeAlt ? `대체 인사말 ${selectedIdx + 1}` : '첫 메시지 (first-message.md)'}</h2>
        </div>

        <CodeEditor
          docKey={`${doc.workspace_dir}:greeting:${selectedIdx}`}
          value={activeAlt ? activeAlt.content : doc.first_message}
          onChange={(val) => {
            if (activeAlt) {
              onChange((prev) => ({
                ...prev,
                greetings: prev.greetings.map((item, i) =>
                  i === selectedIdx ? { ...item, content: val } : item,
                ),
              }));
            } else {
              onChange((prev) => ({ ...prev, first_message: val }));
            }
          }}
          prose
          varReferences={varReferences}
          onJumpFile={onJumpFile}
        />
      </div>
    </div>
  );
}
