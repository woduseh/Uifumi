import { ArrowDown, ArrowUp, Folder, FolderPlus, Plus, Trash2 } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { FocusRequest, LorebookItem, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';

interface LorebookStudioProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

export function LorebookStudio({
  doc,
  focusRequest,
  onChange,
  varReferences,
  onJumpFile,
}: LorebookStudioProps) {
  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState<number>(() =>
    doc.lorebook.findIndex((item) => item.mode !== 'folder'),
  );
  const lastFocusNonceRef = useRef<number | null>(null);

  useEffect(() => {
    if (!focusRequest || focusRequest.nonce === lastFocusNonceRef.current) return;
    const idx = doc.lorebook.findIndex((item) => item.file_path === focusRequest.file);
    if (idx >= 0) {
      lastFocusNonceRef.current = focusRequest.nonce;
      setSelectedIdx(idx);
    }
  }, [focusRequest, doc.lorebook]);

  const folders = useMemo(
    () => doc.lorebook.filter((item) => item.mode === 'folder'),
    [doc.lorebook],
  );

  const visibleEntries = useMemo(() => {
    const q = query.trim().toLowerCase();
    return doc.lorebook
      .map((item, index) => ({ item, index }))
      .filter(({ item }) => {
        if (!q) return true;
        return (
          item.comment.toLowerCase().includes(q) ||
          item.keys.toLowerCase().includes(q) ||
          item.content.toLowerCase().includes(q)
        );
      });
  }, [doc.lorebook, query]);

  const active = selectedIdx >= 0 ? (doc.lorebook[selectedIdx] ?? null) : null;

  const updateActive = (patch: Partial<LorebookItem>) => {
    if (selectedIdx < 0) return;
    onChange((prev) => ({
      ...prev,
      lorebook: prev.lorebook.map((item, idx) =>
        idx === selectedIdx ? { ...item, ...patch } : item,
      ),
    }));
  };

  const addEntry = (isFolder: boolean) => {
    const nextIdx = doc.lorebook.length;
    const id = isFolder
      ? `folder:${crypto.randomUUID()}`
      : `lore_${crypto.randomUUID().slice(0, 8)}`;
    const next: LorebookItem = {
      id,
      file_path: '',
      comment: isFolder ? '새 폴더' : '새 로어북 항목',
      keys: isFolder ? id : '',
      secondary_keys: '',
      insert_order: 100,
      always_active: false,
      selective: false,
      use_regex: false,
      mode: isFolder ? 'folder' : 'normal',
      folder_id: null,
      position: 'before_char',
      depth: 0,
      probability: 100,
      content: '',
    };
    onChange((prev) => ({
      ...prev,
      lorebook: [...prev.lorebook, next],
    }));
    setSelectedIdx(nextIdx);
  };

  const moveItem = (idx: number, delta: -1 | 1) => {
    const target = idx + delta;
    if (target < 0 || target >= doc.lorebook.length) return;
    onChange((prev) => {
      const copy = [...prev.lorebook];
      const [moved] = copy.splice(idx, 1);
      copy.splice(target, 0, moved);
      return { ...prev, lorebook: copy };
    });
    setSelectedIdx((cur) => {
      if (cur === idx) return target;
      if (cur === target) return idx;
      return cur;
    });
  };

  const removeItem = (idx: number) => {
    const nextLen = doc.lorebook.length - 1;
    onChange((prev) => ({
      ...prev,
      lorebook: prev.lorebook.filter((_, i) => i !== idx),
    }));
    setSelectedIdx((cur) => {
      if (nextLen <= 0) return -1;
      if (cur === idx) return Math.min(idx, nextLen - 1);
      if (cur > idx) return cur - 1;
      return cur;
    });
  };

  return (
    <div className="master-detail">
      <div className="master-list">
        <div className="master-toolbar">
          <input
            aria-label="로어북 검색"
            className="text-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="이름, 키워드, 본문 검색"
          />
          <div className="master-toolbar-row">
            <button type="button" className="btn-subtle" onClick={() => addEntry(false)}>
              <Plus size={15} />
              <span>항목 추가</span>
            </button>
            <button type="button" className="btn-ghost" onClick={() => addEntry(true)}>
              <FolderPlus size={15} />
              <span>폴더</span>
            </button>
          </div>
        </div>

        <div className="master-items">
          {visibleEntries.length === 0 && (
            <div className="empty-state">표시할 로어북 항목이 없습니다.</div>
          )}
          {visibleEntries.map(({ item, index }) => {
            const isFolder = item.mode === 'folder';
            return (
              <div
                key={item.id || item.file_path || `lore-${index}`}
                className={`list-item${isFolder ? ' folder' : ''}${selectedIdx === index ? ' selected' : ''}`}
                style={{ paddingLeft: !isFolder && item.folder_id ? 22 : 10 }}
                onClick={() => setSelectedIdx(index)}
              >
                <div className="list-item-main">
                  <span className="list-item-title">
                    {isFolder && <Folder size={13} style={{ marginRight: 6, verticalAlign: -2 }} />}
                    {item.comment || '(제목 없음)'}
                  </span>
                  {!isFolder && (
                    <span className="list-item-sub">
                      {item.always_active || item.mode === 'constant'
                        ? `상시 활성 / 순서 ${item.insert_order}`
                        : `${item.keys || '키워드 없음'} / 순서 ${item.insert_order}`}
                    </span>
                  )}
                </div>
                <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="위로 이동"
                    onClick={() => moveItem(index, -1)}
                  >
                    <ArrowUp size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="아래로 이동"
                    onClick={() => moveItem(index, 1)}
                  >
                    <ArrowDown size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="삭제"
                    onClick={() => removeItem(index)}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>

      <div className="detail-pane">
        {!active ? (
          <div className="empty-state">왼쪽 목록에서 편집할 로어북 항목을 선택해 주세요.</div>
        ) : active.mode === 'folder' ? (
          <div className="sheet-scroll">
            <div className="sheet-inner">
              <h2>로어북 폴더 설정</h2>
              <div className="form-grid-2">
                <div className="field-row">
                  <label htmlFor="lore-folder-name">폴더 이름</label>
                  <input
                    id="lore-folder-name"
                    className="text-input"
                    value={active.comment}
                    onChange={(e) => updateActive({ comment: e.target.value })}
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="lore-folder-order">삽입 순서</label>
                  <input
                    id="lore-folder-order"
                    type="number"
                    className="text-input"
                    value={active.insert_order}
                    onChange={(e) => updateActive({ insert_order: Number(e.target.value) })}
                  />
                </div>
              </div>
            </div>
          </div>
        ) : (
          <>
            <div className="detail-header">
              <h2>{active.comment || '제목 없는 로어북'}</h2>
              {active.file_path && <span className="doc-kind-text">{active.file_path}</span>}
            </div>

            <div className="props-panel">
              <div className="field-row">
                <label htmlFor="lore-comment">항목 이름</label>
                <input
                  id="lore-comment"
                  className="text-input"
                  value={active.comment}
                  onChange={(e) => updateActive({ comment: e.target.value })}
                />
              </div>

              <div className="field-row">
                <label htmlFor="lore-keys">활성 키워드 (쉼표 구분)</label>
                <input
                  id="lore-keys"
                  className="text-input"
                  value={active.keys}
                  onChange={(e) => updateActive({ keys: e.target.value })}
                />
              </div>

              <div className="field-row">
                <label htmlFor="lore-order">삽입 순서</label>
                <input
                  id="lore-order"
                  type="number"
                  className="text-input"
                  value={active.insert_order}
                  onChange={(e) => updateActive({ insert_order: Number(e.target.value) })}
                />
              </div>

              <div className="field-row">
                <label htmlFor="lore-folder">소속 폴더</label>
                <select
                  id="lore-folder"
                  className="select-input"
                  value={active.folder_id ?? ''}
                  onChange={(e) => updateActive({ folder_id: e.target.value || null })}
                >
                  <option value="">(폴더 없음)</option>
                  {folders.map((f) => (
                    <option key={f.id} value={f.keys || f.id}>
                      {f.comment}
                    </option>
                  ))}
                </select>
              </div>

              <label className="prop-check">
                <input
                  type="checkbox"
                  checked={active.always_active}
                  onChange={(e) => updateActive({ always_active: e.target.checked })}
                />
                <span>상시 활성</span>
              </label>

              <label className="prop-check">
                <input
                  type="checkbox"
                  checked={active.use_regex}
                  onChange={(e) => updateActive({ use_regex: e.target.checked })}
                />
                <span>정규식 매칭</span>
              </label>
            </div>

            <CodeEditor
              docKey={`${doc.workspace_dir}:lore:${active.id || active.file_path}`}
              value={active.content}
              onChange={(val) => updateActive({ content: val })}
              prose
              varReferences={varReferences}
              onJumpFile={onJumpFile}
            />
          </>
        )}
      </div>
    </div>
  );
}
