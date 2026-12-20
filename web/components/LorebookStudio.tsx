import {
  ArrowDown,
  ArrowUp,
  ChevronDown,
  ChevronUp,
  Folder,
  FolderPlus,
  GripVertical,
  Plus,
  Search,
  Trash2,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useResizablePane } from '../hooks/useResizablePane';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import { type DropPosition, remapSelectedIndex, reorderLorebook } from '../lib/reorder';
import type {
  DiagnosticFinding,
  FocusRequest,
  LorebookItem,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { ResizeHandle } from './ResizeHandle';
import { Select } from './Select';

interface LorebookStudioProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
  onNotifyUndo?: (text: string, onUndo: () => void) => void;
}

const LORE_ROW_HEIGHT = 58;
const LORE_FOLDER_HEIGHT = 42;
const LORE_ROW_GAP = 3;
const LORE_FOLDER_TOP_GAP = 6;

function findFirstVisibleIndex(tops: number[], heights: number[], scrollTop: number): number {
  let lo = 0;
  let hi = tops.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (tops[mid] + heights[mid] < scrollTop) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

export function LorebookStudio({
  doc,
  focusRequest,
  findings,
  onChange,
  varReferences,
  onJumpFile,
  onNotifyUndo,
}: LorebookStudioProps) {
  const [query, setQuery] = useState('');
  const [propsOpen, setPropsOpen] = useState(true);
  const [selectedIdx, setSelectedIdx] = useState<number>(() =>
    doc.lorebook.findIndex((item) => item.mode !== 'folder'),
  );
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [dropTarget, setDropTarget] = useState<{ index: number; pos: DropPosition } | null>(null);
  const [listScrollTop, setListScrollTop] = useState(0);
  const [listViewportHeight, setListViewportHeight] = useState(640);
  const lastFocusNonceRef = useRef<number | null>(null);
  const listScrollRef = useRef<HTMLDivElement | null>(null);

  const masterPane = useResizablePane({
    storageKey: 'uifumi.pane.master.v1',
    defaultWidth: 296,
    minWidth: 220,
    maxWidth: 440,
    direction: 'right',
  });

  useEffect(() => {
    const el = listScrollRef.current;
    if (!el) return;
    const sync = () => {
      const h = el.clientHeight || 640;
      setListViewportHeight((prev) => (prev === h ? prev : h));
    };
    sync();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(sync);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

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

  const listLayout = useMemo(() => {
    const tops: number[] = [];
    const heights: number[] = [];
    let y = 0;
    for (let i = 0; i < visibleEntries.length; i += 1) {
      const isFolder = visibleEntries[i].item.mode === 'folder';
      if (isFolder && i > 0) {
        y += LORE_FOLDER_TOP_GAP;
      }
      const h = isFolder ? LORE_FOLDER_HEIGHT : LORE_ROW_HEIGHT;
      tops.push(y);
      heights.push(h);
      y += h + LORE_ROW_GAP;
    }
    return { tops, heights, totalHeight: Math.max(0, y - LORE_ROW_GAP) };
  }, [visibleEntries]);

  useEffect(() => {
    if (!focusRequest || focusRequest.nonce === lastFocusNonceRef.current) return;
    const idx = doc.lorebook.findIndex((item) => item.file_path === focusRequest.file);
    if (idx >= 0) {
      lastFocusNonceRef.current = focusRequest.nonce;
      setSelectedIdx(idx);
      const visIdx = visibleEntries.findIndex((entry) => entry.index === idx);
      const el = listScrollRef.current;
      if (el && visIdx >= 0) {
        const top = listLayout.tops[visIdx];
        const bottom = top + listLayout.heights[visIdx];
        if (top < el.scrollTop || bottom > el.scrollTop + el.clientHeight) {
          el.scrollTop = Math.max(0, top - 24);
          setListScrollTop(el.scrollTop);
        }
      }
    }
  }, [focusRequest, doc.lorebook, visibleEntries, listLayout]);

  const virtualWindowIndices = useMemo(() => {
    const total = visibleEntries.length;
    if (total === 0) return [];
    const first = findFirstVisibleIndex(listLayout.tops, listLayout.heights, listScrollTop);
    const start = Math.max(0, first - 8);
    const bottomEdge = listScrollTop + Math.max(listViewportHeight, 480);
    let end = first;
    while (end < total && listLayout.tops[end] <= bottomEdge) {
      end += 1;
    }
    end = Math.min(total, end + 8);
    const indices: number[] = [];
    for (let i = start; i < end; i += 1) {
      indices.push(i);
    }
    if (dragIdx !== null) {
      const dragVisIdx = visibleEntries.findIndex((entry) => entry.index === dragIdx);
      if (dragVisIdx >= 0 && (dragVisIdx < start || dragVisIdx >= end)) {
        indices.push(dragVisIdx);
      }
    }
    return indices;
  }, [visibleEntries, listLayout, listScrollTop, listViewportHeight, dragIdx]);

  const active = selectedIdx >= 0 ? (doc.lorebook[selectedIdx] ?? null) : null;
  const activeFile = active
    ? active.file_path || (active.comment ? `lorebook/${active.comment}` : '')
    : '';
  const activeDiags = useMemo(
    () => filterFindingsForFile(findings, activeFile),
    [findings, activeFile],
  );
  const activeFocusLine =
    focusRequest && activeFile && focusRequest.file === activeFile && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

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

  const handleDropLore = (targetIndex: number, pos: DropPosition) => {
    if (dragIdx === null || dragIdx === targetIndex) {
      setDragIdx(null);
      setDropTarget(null);
      return;
    }
    const { next, insertedIndex } = reorderLorebook(doc.lorebook, dragIdx, targetIndex, pos);
    onChange((prev) => ({ ...prev, lorebook: next }));
    setSelectedIdx((cur) => remapSelectedIndex(cur, dragIdx, insertedIndex));
    setDragIdx(null);
    setDropTarget(null);
  };

  const removeItem = (idx: number) => {
    const removed = doc.lorebook[idx];
    if (!removed) return;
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
    const label = removed.comment || (removed.mode === 'folder' ? '폴더' : '항목');
    onNotifyUndo?.(`로어북 '${label}'을(를) 삭제했습니다.`, () => {
      onChange((prev) => {
        const copy = [...prev.lorebook];
        copy.splice(Math.min(idx, copy.length), 0, removed);
        return { ...prev, lorebook: copy };
      });
      setSelectedIdx(idx);
    });
  };

  const draggingIsFolder = dragIdx !== null && doc.lorebook[dragIdx]?.mode === 'folder';

  return (
    <div className="master-detail">
      <div className="master-list" style={{ width: masterPane.width }}>
        <div className="master-toolbar">
          <div className="search-input-wrap">
            <Search size={14} className="search-input-icon" aria-hidden="true" />
            <input
              aria-label="로어북 검색"
              className="text-input"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="이름, 키워드, 본문 검색"
            />
            {query && (
              <button
                type="button"
                className="icon-mini search-input-clear"
                aria-label="검색어 지우기"
                onClick={() => setQuery('')}
              >
                <X size={13} />
              </button>
            )}
          </div>
          <div className="master-toolbar-row">
            <button type="button" className="btn-subtle btn-grow" onClick={() => addEntry(false)}>
              <Plus size={15} />
              <span>항목 추가</span>
            </button>
            <button type="button" className="btn-subtle" onClick={() => addEntry(true)}>
              <FolderPlus size={15} />
              <span>폴더</span>
            </button>
          </div>
        </div>

        <div
          ref={listScrollRef}
          className="master-items"
          onScroll={(e) => setListScrollTop(e.currentTarget.scrollTop)}
        >
          {visibleEntries.length === 0 ? (
            <div className="empty-state">표시할 로어북 항목이 없습니다.</div>
          ) : (
            <div style={{ position: 'relative', height: listLayout.totalHeight, flexShrink: 0 }}>
              {virtualWindowIndices.map((visIdx) => {
                const { item, index } = visibleEntries[visIdx];
                const isFolder = item.mode === 'folder';
                const dropClass =
                  dropTarget?.index === index
                    ? dropTarget.pos === 'into'
                      ? ' drop-into'
                      : dropTarget.pos === 'before'
                        ? ' drop-before'
                        : ' drop-after'
                    : '';
                return (
                  <div
                    key={item.id || item.file_path || `lore-${index}`}
                    draggable
                    className={`list-item${isFolder ? ' folder' : ''}${selectedIdx === index ? ' selected' : ''}${dragIdx === index ? ' dragging' : ''}${dropClass}`}
                    style={{
                      position: 'absolute',
                      top: listLayout.tops[visIdx],
                      left: 0,
                      right: 0,
                      height: listLayout.heights[visIdx],
                      marginTop: 0,
                      paddingLeft: !isFolder && item.folder_id ? 24 : 12,
                    }}
                    onClick={() => setSelectedIdx(index)}
                    onDragStart={(e) => {
                      setDragIdx(index);
                      e.dataTransfer.effectAllowed = 'move';
                      e.dataTransfer.setData('text/plain', String(index));
                    }}
                    onDragOver={(e) => {
                      if (dragIdx === null || dragIdx === index) return;
                      e.preventDefault();
                      const rect = e.currentTarget.getBoundingClientRect();
                      const relY = (e.clientY - rect.top) / rect.height;
                      let pos: DropPosition;
                      if (isFolder && !draggingIsFolder && relY >= 0.22 && relY <= 0.78) {
                        pos = 'into';
                      } else {
                        pos = relY < 0.5 ? 'before' : 'after';
                      }
                      setDropTarget({ index, pos });
                    }}
                    onDragLeave={() => {
                      if (dropTarget?.index === index) setDropTarget(null);
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      if (dropTarget) handleDropLore(dropTarget.index, dropTarget.pos);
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
                      aria-current={selectedIdx === index ? 'true' : undefined}
                      onClick={(e) => {
                        e.stopPropagation();
                        setSelectedIdx(index);
                      }}
                    >
                      <span className="list-item-title">
                        {isFolder && (
                          <Folder size={13} style={{ marginRight: 6, verticalAlign: -2 }} />
                        )}
                        {item.comment || '(제목 없음)'}
                      </span>
                      {!isFolder && (
                        <span className="list-item-sub">
                          {item.always_active || item.mode === 'constant'
                            ? `상시 활성 · 순서 ${item.insert_order}`
                            : `${item.keys || '키워드 없음'} · 순서 ${item.insert_order}`}
                        </span>
                      )}
                    </button>
                    <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        className="icon-mini"
                        aria-label="위로 이동"
                        disabled={index === 0}
                        onClick={() => moveItem(index, -1)}
                      >
                        <ArrowUp size={14} />
                      </button>
                      <button
                        type="button"
                        className="icon-mini"
                        aria-label="아래로 이동"
                        disabled={index === doc.lorebook.length - 1}
                        onClick={() => moveItem(index, 1)}
                      >
                        <ArrowDown size={14} />
                      </button>
                      <button
                        type="button"
                        className="icon-mini danger"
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
          )}
        </div>
      </div>

      <ResizeHandle label="로어북 목록 폭 조절" {...masterPane.handleProps} />

      <div className="detail-pane">
        {!active ? (
          <div className="empty-state">왼쪽 목록에서 편집할 로어북 항목을 선택해 주세요.</div>
        ) : active.mode === 'folder' ? (
          <div className="sheet-scroll">
            <div className="sheet-inner">
              <section className="sheet-section">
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
              </section>
            </div>
          </div>
        ) : (
          <>
            <div className="detail-header">
              <div className="detail-header-title">
                <h2>{active.comment || '제목 없는 로어북'}</h2>
                {active.file_path && <span className="field-filename">{active.file_path}</span>}
              </div>
              <button
                type="button"
                className="btn-ghost btn-compact"
                aria-expanded={propsOpen}
                onClick={() => setPropsOpen((v) => !v)}
              >
                {propsOpen ? <ChevronUp size={15} /> : <ChevronDown size={15} />}
                <span>{propsOpen ? '속성 접기' : '속성 펼치기'}</span>
              </button>
            </div>

            {propsOpen && (
              <div className="props-panel">
                <div
                  className="props-grid"
                  style={{ gridTemplateColumns: 'repeat(auto-fit, minmax(185px, 1fr))' }}
                >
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
                    <Select
                      id="lore-folder"
                      value={active.folder_id ?? ''}
                      options={[
                        { value: '', label: '(폴더 없음)' },
                        ...folders.map((f) => ({ value: f.keys || f.id, label: f.comment })),
                      ]}
                      onChange={(val) => updateActive({ folder_id: val || null })}
                    />
                  </div>

                  <div className="field-row">
                    <label htmlFor="lore-position">삽입 위치</label>
                    <Select
                      id="lore-position"
                      value={active.position || 'before_char'}
                      options={[
                        { value: 'before_char', label: '캐릭터 앞 (before_char)' },
                        { value: 'after_char', label: '캐릭터 뒤 (after_char)' },
                        { value: 'at_depth', label: '깊이 지정 (at_depth)' },
                        ...(active.position &&
                        !['before_char', 'after_char', 'at_depth'].includes(active.position)
                          ? [{ value: active.position, label: active.position }]
                          : []),
                      ]}
                      onChange={(val) => updateActive({ position: val })}
                    />
                  </div>

                  <div className="field-row">
                    <label htmlFor="lore-depth">삽입 깊이 (Depth)</label>
                    <input
                      id="lore-depth"
                      type="number"
                      className="text-input"
                      value={active.depth}
                      onChange={(e) => updateActive({ depth: Number(e.target.value) })}
                    />
                  </div>

                  <div className="field-row">
                    <label htmlFor="lore-prob">발동 확률 (%)</label>
                    <input
                      id="lore-prob"
                      type="number"
                      min={0}
                      max={100}
                      className="text-input"
                      value={active.probability}
                      onChange={(e) => {
                        const prob = Math.max(0, Math.min(100, Number(e.target.value) || 0));
                        updateActive({
                          probability: prob,
                          ...(prob < 100 ? { use_probability: true } : {}),
                        });
                      }}
                    />
                  </div>
                </div>

                {active.selective && (
                  <div className="props-grid" style={{ marginTop: 10 }}>
                    <div className="field-row">
                      <label htmlFor="lore-second-keys">보조 키워드 (쉼표 구분)</label>
                      <input
                        id="lore-second-keys"
                        className="text-input"
                        value={active.secondary_keys}
                        onChange={(e) => updateActive({ secondary_keys: e.target.value })}
                      />
                    </div>
                    <div className="field-row">
                      <label htmlFor="lore-sel-logic">보조 매칭 논리</label>
                      <Select
                        id="lore-sel-logic"
                        value={String(active.selective_logic ?? 0)}
                        options={[
                          { value: '0', label: '하나라도 포함 (AND ANY)' },
                          { value: '3', label: '모두 포함 (AND ALL)' },
                          { value: '2', label: '하나라도 있으면 제외 (NOT ANY)' },
                          { value: '1', label: '모두 있을 때만 제외 (NOT ALL)' },
                        ]}
                        onChange={(val) => updateActive({ selective_logic: Number(val) })}
                      />
                    </div>
                  </div>
                )}

                <div className="props-switches">
                  <label className="prop-check">
                    <input
                      type="checkbox"
                      checked={active.enabled !== false}
                      onChange={(e) =>
                        updateActive({ enabled: e.target.checked ? undefined : false })
                      }
                    />
                    <span>항목 활성</span>
                  </label>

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
                      checked={active.selective}
                      onChange={(e) => updateActive({ selective: e.target.checked })}
                    />
                    <span>보조 키워드 조건</span>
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
              </div>
            )}

            <CodeEditor
              docKey={`${doc.workspace_dir}:lore:${active.id || active.file_path}`}
              value={active.content}
              onChange={(val) => updateActive({ content: val })}
              prose
              filePath={activeFile}
              varReferences={varReferences}
              diagnostics={activeDiags}
              focusLine={activeFocusLine}
              onJumpFile={onJumpFile}
            />
          </>
        )}
      </div>
    </div>
  );
}
