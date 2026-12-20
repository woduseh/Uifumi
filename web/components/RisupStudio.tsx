import { ArrowDown, ArrowUp, GripVertical, Plus, Search, Trash2, X } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useResizablePane } from '../hooks/useResizablePane';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import { remapSelectedIndex, reorderList } from '../lib/reorder';
import { type ToggleItem, parseToggleLines, serializeToggleLines } from '../lib/toggle-model';
import type {
  DiagnosticFinding,
  FocusRequest,
  PromptBlockItem,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { DraftListInput } from './DraftListInput';
import { ResizeHandle } from './ResizeHandle';
import { Select } from './Select';

const PROMPT_TYPE_LABELS: Record<string, string> = {
  plain: '일반 프롬프트',
  jailbreak: '탈옥 프롬프트',
  cot: '생각의 사슬',
  chatML: 'ChatML',
  persona: '페르소나',
  description: '캐릭터 설명',
  lorebook: '로어북',
  postEverything: '최후 삽입',
  memory: '메모리',
  authornote: '작가 노트',
  chat: '채팅 히스토리',
  cache: '캐시',
};

const SLOT_ROLE2_TYPES = new Set([
  'persona',
  'description',
  'lorebook',
  'authornote',
  'memory',
  'postEverything',
  'posteverything',
]);

interface RisupStudioProps {
  doc: WorkspaceDocument;
  mode: 'prompts' | 'toggles';
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
  onNotifyUndo?: (text: string, onUndo: () => void) => void;
}

export function RisupStudio({
  doc,
  mode,
  focusRequest,
  findings,
  onChange,
  varReferences,
  onJumpFile,
  onNotifyUndo,
}: RisupStudioProps) {
  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState(0);
  const [toggleMode, setToggleMode] = useState<'visual' | 'raw'>('visual');
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [dropTarget, setDropTarget] = useState<{ index: number; pos: 'before' | 'after' } | null>(
    null,
  );
  const lastFocusNonceRef = useRef<number | null>(null);

  const masterPane = useResizablePane({
    storageKey: 'uifumi.pane.master.v1',
    defaultWidth: 296,
    minWidth: 220,
    maxWidth: 440,
    direction: 'right',
  });

  useEffect(() => {
    if (!focusRequest || focusRequest.nonce === lastFocusNonceRef.current) return;
    const idx = doc.prompts.findIndex((item) => item.file_path === focusRequest.file);
    if (idx >= 0) {
      lastFocusNonceRef.current = focusRequest.nonce;
      setSelectedIdx(idx);
    }
  }, [focusRequest, doc.prompts]);

  const visiblePrompts = useMemo(() => {
    const q = query.trim().toLowerCase();
    return doc.prompts
      .map((item, index) => ({ item, index }))
      .filter(({ item }) => {
        if (!q) return true;
        return (
          (item.name ?? '').toLowerCase().includes(q) ||
          item.type.toLowerCase().includes(q) ||
          item.text.toLowerCase().includes(q)
        );
      });
  }, [doc.prompts, query]);

  const toggleItems = useMemo(() => parseToggleLines(doc.toggles), [doc.toggles]);

  const visibleToggleEntries = useMemo(
    () =>
      toggleItems
        .map((item, idx) => ({ item, idx }))
        .filter(({ item }) => !(item.type === 'raw' && item.line.trim() === '')),
    [toggleItems],
  );

  const updateToggleItems = (next: ToggleItem[]) => {
    onChange((p) => ({ ...p, toggles: serializeToggleLines(next) }));
  };

  const active = doc.prompts[selectedIdx] ?? null;
  const activePromptFile = active ? active.file_path || `prompts/${active.id}` : '';
  const activePromptDiags = useMemo(
    () => filterFindingsForFile(findings, activePromptFile),
    [findings, activePromptFile],
  );
  const activePromptFocusLine =
    focusRequest && activePromptFile && focusRequest.file === activePromptFile && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

  if (mode === 'toggles') {
    const togglesDiags = filterFindingsForFile(findings, 'toggles.txt');
    const togglesFocus =
      focusRequest?.file === 'toggles.txt' && focusRequest.line
        ? { line: focusRequest.line, nonce: focusRequest.nonce }
        : null;
    const isRisup = doc.kind === 'risup';

    return (
      <div className="sheet-scroll">
        <div className="sheet-inner">
          <div className="welcome-tabs-row">
            <h2>{isRisup ? '커스텀 토글 및 기본 변수' : '커스텀 토글'}</h2>
            <div className="segmented" role="tablist" aria-label="토글 편집 방식">
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={toggleMode === 'visual'}
                onClick={() => setToggleMode('visual')}
              >
                비주얼 편집
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={toggleMode === 'raw'}
                onClick={() => setToggleMode('raw')}
              >
                원문 (toggles.txt)
              </button>
            </div>
          </div>

          {toggleMode === 'visual' ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <div className="master-toolbar-row">
                <button
                  type="button"
                  className="btn-subtle"
                  onClick={() =>
                    updateToggleItems([
                      ...toggleItems,
                      {
                        type: 'toggle',
                        key: `opt_${visibleToggleEntries.length + 1}`,
                        label: '새 스위치',
                      },
                    ])
                  }
                >
                  <Plus size={15} />
                  <span>스위치 추가</span>
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() =>
                    updateToggleItems([
                      ...toggleItems,
                      {
                        type: 'select',
                        key: `mode_${visibleToggleEntries.length + 1}`,
                        label: '선택 옵션',
                        options: ['기본', '상세'],
                      },
                    ])
                  }
                >
                  <span>선택형 추가</span>
                </button>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() =>
                    updateToggleItems([
                      ...toggleItems,
                      { type: 'group', value: '새 그룹' },
                      { type: 'groupEnd' },
                    ])
                  }
                >
                  <span>그룹 추가</span>
                </button>
              </div>

              <div className="recent-list">
                {visibleToggleEntries.length === 0 && (
                  <div className="empty-state">정의된 커스텀 토글이 없습니다.</div>
                )}
                {visibleToggleEntries.map(({ item, idx }) => (
                  <div key={`${item.type}-${idx}`} className="toggle-row">
                    <span className="doc-kind-text" style={{ width: 72 }}>
                      {item.type}
                    </span>
                    {'key' in item ? (
                      <>
                        <input
                          aria-label="토글 키"
                          className="text-input mono"
                          style={{ maxWidth: 160 }}
                          value={item.key}
                          onChange={(e) => {
                            const copy = [...toggleItems];
                            copy[idx] = { ...item, key: e.target.value };
                            updateToggleItems(copy);
                          }}
                        />
                        <input
                          aria-label="토글 라벨"
                          className="text-input"
                          value={item.label}
                          onChange={(e) => {
                            const copy = [...toggleItems];
                            copy[idx] = { ...item, label: e.target.value };
                            updateToggleItems(copy);
                          }}
                        />
                        {item.type === 'select' && (
                          <DraftListInput
                            ariaLabel="선택지 목록"
                            values={item.options}
                            preserveEmpty
                            onCommit={(options) => {
                              const copy = [...toggleItems];
                              copy[idx] = {
                                ...item,
                                options,
                                hasOptionsDelimiter:
                                  options.length > 0 ? true : item.hasOptionsDelimiter,
                              };
                              updateToggleItems(copy);
                            }}
                          />
                        )}
                      </>
                    ) : 'value' in item ? (
                      <input
                        aria-label="구분 이름"
                        className="text-input"
                        value={item.value}
                        onChange={(e) => {
                          const copy = [...toggleItems];
                          copy[idx] = { ...item, value: e.target.value };
                          updateToggleItems(copy);
                        }}
                      />
                    ) : item.type === 'raw' ? (
                      <input
                        aria-label="원문 줄"
                        className="text-input mono"
                        value={item.line}
                        onChange={(e) => {
                          const copy = [...toggleItems];
                          copy[idx] = { type: 'raw', line: e.target.value };
                          updateToggleItems(copy);
                        }}
                      />
                    ) : (
                      <span className="list-item-sub">그룹 닫기</span>
                    )}
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="삭제"
                      onClick={() => updateToggleItems(toggleItems.filter((_, i) => i !== idx))}
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                ))}
              </div>
            </div>
          ) : (
            <CodeEditor
              docKey={`${doc.workspace_dir}:toggles-raw`}
              value={doc.toggles}
              onChange={(val) => onChange((p) => ({ ...p, toggles: val }))}
              language="plain"
              bordered
              diagnostics={togglesDiags}
              focusLine={togglesFocus}
              onJumpFile={onJumpFile}
            />
          )}

          {isRisup && (
            <div className="field-row">
              <label>템플릿 기본 변수 (variables.txt)</label>
              <CodeEditor
                docKey={`${doc.workspace_dir}:risup-vars`}
                value={doc.variables}
                onChange={(val) => onChange((p) => ({ ...p, variables: val }))}
                language="plain"
                bordered
              />
            </div>
          )}
        </div>
      </div>
    );
  }

  const updateActive = (patch: Partial<PromptBlockItem>) => {
    onChange((prev) => ({
      ...prev,
      prompts: prev.prompts.map((item, i) => (i === selectedIdx ? { ...item, ...patch } : item)),
    }));
  };

  const addPrompt = () => {
    const nextIdx = doc.prompts.length;
    const next: PromptBlockItem = {
      id: `prompt_${crypto.randomUUID().slice(0, 8)}`,
      file_path: '',
      type: 'plain',
      type2: 'normal',
      role: 'system',
      name: '새 프롬프트 블록',
      text: '',
    };
    onChange((prev) => ({
      ...prev,
      prompts: [...prev.prompts, next],
    }));
    setSelectedIdx(nextIdx);
  };

  const movePrompt = (idx: number, delta: -1 | 1) => {
    const target = idx + delta;
    if (target < 0 || target >= doc.prompts.length) return;
    onChange((prev) => {
      const copy = [...prev.prompts];
      const [moved] = copy.splice(idx, 1);
      copy.splice(target, 0, moved);
      return { ...prev, prompts: copy };
    });
    setSelectedIdx((cur) => (cur === idx ? target : cur === target ? idx : cur));
  };

  const dropPrompt = (targetIndex: number, pos: 'before' | 'after') => {
    if (dragIdx === null || dragIdx === targetIndex) {
      setDragIdx(null);
      setDropTarget(null);
      return;
    }
    const { next, insertedIndex } = reorderList(doc.prompts, dragIdx, targetIndex, pos);
    onChange((prev) => ({ ...prev, prompts: next }));
    setSelectedIdx((cur) => remapSelectedIndex(cur, dragIdx, insertedIndex));
    setDragIdx(null);
    setDropTarget(null);
  };

  const removePrompt = (idx: number) => {
    const removed = doc.prompts[idx];
    if (!removed) return;
    const nextLen = doc.prompts.length - 1;
    onChange((prev) => ({
      ...prev,
      prompts: prev.prompts.filter((_, i) => i !== idx),
    }));
    setSelectedIdx((cur) => {
      if (nextLen <= 0) return 0;
      if (cur === idx) return Math.min(idx, nextLen - 1);
      if (cur > idx) return cur - 1;
      return cur;
    });
    const label = removed.name || PROMPT_TYPE_LABELS[removed.type] || removed.type;
    onNotifyUndo?.(`프롬프트 블록 '${label}'을(를) 삭제했습니다.`, () => {
      onChange((prev) => {
        const copy = [...prev.prompts];
        copy.splice(Math.min(idx, copy.length), 0, removed);
        return { ...prev, prompts: copy };
      });
      setSelectedIdx(idx);
    });
  };

  return (
    <div className="master-detail">
      <div className="master-list" style={{ width: masterPane.width }}>
        <div className="master-toolbar">
          <div className="search-input-wrap">
            <Search size={14} className="search-input-icon" aria-hidden="true" />
            <input
              aria-label="프롬프트 블록 검색"
              className="text-input"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="블록 이름, 타입, 본문 검색"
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
          <button
            type="button"
            className="btn-subtle"
            style={{ width: '100%' }}
            onClick={addPrompt}
          >
            <Plus size={15} />
            <span>프롬프트 블록 추가</span>
          </button>
        </div>

        <div className="master-items">
          {visiblePrompts.map(({ item, index }) => {
            const dropClass =
              dropTarget?.index === index
                ? dropTarget.pos === 'before'
                  ? ' drop-before'
                  : ' drop-after'
                : '';
            return (
              <div
                key={item.id || item.file_path || `prompt-${index}`}
                draggable
                className={`list-item${selectedIdx === index ? ' selected' : ''}${dragIdx === index ? ' dragging' : ''}${dropClass}`}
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
                  const pos = e.clientY < rect.top + rect.height / 2 ? 'before' : 'after';
                  setDropTarget({ index, pos });
                }}
                onDragLeave={() => {
                  if (dropTarget?.index === index) setDropTarget(null);
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  if (dropTarget) dropPrompt(dropTarget.index, dropTarget.pos);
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
                    {item.name || PROMPT_TYPE_LABELS[item.type] || item.type}
                  </span>
                  <span className="list-item-sub">
                    {PROMPT_TYPE_LABELS[item.type] ?? item.type}
                    {(() => {
                      const effectiveRole = SLOT_ROLE2_TYPES.has(item.type)
                        ? (item.role2 ?? item.role)
                        : item.role;
                      return effectiveRole ? ` · ${effectiveRole}` : '';
                    })()}
                  </span>
                </button>
                <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="위로 이동"
                    disabled={index === 0}
                    onClick={() => movePrompt(index, -1)}
                  >
                    <ArrowUp size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="아래로 이동"
                    disabled={index === doc.prompts.length - 1}
                    onClick={() => movePrompt(index, 1)}
                  >
                    <ArrowDown size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini danger"
                    aria-label="삭제"
                    onClick={() => removePrompt(index)}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      </div>

      <ResizeHandle label="프롬프트 목록 폭 조절" {...masterPane.handleProps} />

      <div className="detail-pane">
        {!active ? (
          <div className="empty-state">편집할 프롬프트 블록을 선택해 주세요.</div>
        ) : (
          <>
            <div className="detail-header">
              <div className="detail-header-title">
                <h2>{active.name || PROMPT_TYPE_LABELS[active.type] || active.type}</h2>
                {active.file_path && <span className="field-filename">{active.file_path}</span>}
              </div>
            </div>

            <div className="props-panel">
              <div className="props-grid">
                <div className="field-row">
                  <label htmlFor="pr-name">블록 이름</label>
                  <input
                    id="pr-name"
                    className="text-input"
                    value={active.name ?? ''}
                    onChange={(e) => updateActive({ name: e.target.value })}
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="pr-type">블록 타입</label>
                  <Select
                    id="pr-type"
                    value={active.type}
                    options={Object.entries(PROMPT_TYPE_LABELS).map(([k, label]) => ({
                      value: k,
                      label: `${label} (${k})`,
                    }))}
                    onChange={(val) => updateActive({ type: val })}
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="pr-role">
                    {SLOT_ROLE2_TYPES.has(active.type) ? '역할 (role2)' : '역할 (Role)'}
                  </label>
                  <Select
                    id="pr-role"
                    value={
                      SLOT_ROLE2_TYPES.has(active.type)
                        ? (active.role2 ?? active.role ?? 'system')
                        : (active.role ?? 'system')
                    }
                    options={[
                      { value: 'system', label: 'system' },
                      { value: 'user', label: 'user' },
                      { value: 'bot', label: 'bot' },
                    ]}
                    onChange={(val) =>
                      SLOT_ROLE2_TYPES.has(active.type)
                        ? updateActive({ role2: val })
                        : updateActive({ role: val })
                    }
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="pr-type2">세부 분류 (type2)</label>
                  <Select
                    id="pr-type2"
                    value={active.type2 ?? 'normal'}
                    options={[
                      { value: 'normal', label: 'normal' },
                      { value: 'main', label: 'main' },
                      { value: 'globalNote', label: 'globalNote' },
                    ]}
                    onChange={(val) => updateActive({ type2: val })}
                  />
                </div>
                {active.type === 'chat' && (
                  <>
                    <div className="field-row">
                      <label htmlFor="pr-range-start">채팅 범위 시작 (rangeStart)</label>
                      <input
                        id="pr-range-start"
                        type="number"
                        className="text-input mono"
                        value={active.range_start ?? ''}
                        placeholder="0"
                        onChange={(e) => {
                          const raw = e.target.value.trim();
                          const parsed = raw === '' ? undefined : Number(raw);
                          updateActive({
                            range_start:
                              parsed !== undefined && Number.isFinite(parsed) ? parsed : undefined,
                          });
                        }}
                      />
                    </div>
                    <div className="field-row">
                      <label htmlFor="pr-range-end">채팅 범위 끝 (rangeEnd · 숫자 또는 end)</label>
                      <input
                        id="pr-range-end"
                        className="text-input mono"
                        value={
                          active.range_end === undefined || active.range_end === null
                            ? ''
                            : String(active.range_end)
                        }
                        placeholder="end"
                        onChange={(e) => {
                          const raw = e.target.value.trim();
                          if (!raw) {
                            updateActive({ range_end: undefined });
                          } else if (raw === 'end') {
                            updateActive({ range_end: 'end' });
                          } else {
                            const n = Number(raw);
                            updateActive({ range_end: Number.isFinite(n) ? n : raw });
                          }
                        }}
                      />
                    </div>
                  </>
                )}
                {(active.type === 'cache' || active.cache_role !== undefined) && (
                  <div className="field-row">
                    <label htmlFor="pr-cache-role">캐시 역할 (cacheRole)</label>
                    <Select
                      id="pr-cache-role"
                      value={active.cache_role ?? ''}
                      options={[
                        { value: '', label: '미지정' },
                        { value: 'all', label: 'all' },
                        { value: 'system', label: 'system' },
                        { value: 'user', label: 'user' },
                        { value: 'bot', label: 'bot' },
                      ]}
                      onChange={(val) => updateActive({ cache_role: val || undefined })}
                    />
                  </div>
                )}
              </div>
            </div>

            {active.type === 'authornote' && (
              <div
                className="props-panel"
                style={{ gridTemplateColumns: 'minmax(0, 1fr)', borderTop: 'none' }}
              >
                <div className="field-row">
                  <label htmlFor="pr-default-text">
                    기본 작가 노트 (defaultText · 입력 없을 때 대체)
                  </label>
                  <textarea
                    id="pr-default-text"
                    className="text-input mono"
                    rows={2}
                    style={{ height: 'auto', padding: '8px 10px', resize: 'vertical' }}
                    value={active.default_text ?? ''}
                    onChange={(e) =>
                      updateActive({
                        default_text: e.target.value === '' ? undefined : e.target.value,
                      })
                    }
                    placeholder="작가 노트가 비어 있을 때 대신 삽입할 기본 텍스트"
                  />
                </div>
              </div>
            )}

            {(active.inner_format !== undefined ||
              ['description', 'persona', 'lorebook', 'memory', 'authornote'].includes(
                active.type,
              )) && (
              <div
                className="props-panel"
                style={{ gridTemplateColumns: 'minmax(0, 1fr)', borderTop: 'none' }}
              >
                <div className="field-row">
                  <label htmlFor="pr-inner-format">
                    래핑 템플릿 (innerFormat · {'{{slot}}'} 위치에 슬롯 본문 삽입)
                  </label>
                  <textarea
                    id="pr-inner-format"
                    className="text-input mono"
                    rows={3}
                    style={{ height: 'auto', padding: '8px 10px', resize: 'vertical' }}
                    value={active.inner_format ?? ''}
                    onChange={(e) =>
                      updateActive({
                        inner_format: e.target.value === '' ? undefined : e.target.value,
                      })
                    }
                    placeholder="예: <character_info>\n{{slot}}\n</character_info>"
                  />
                </div>
              </div>
            )}

            <CodeEditor
              docKey={`${doc.workspace_dir}:prompt:${active.id || active.file_path}`}
              value={active.text}
              onChange={(val) => updateActive({ text: val })}
              prose
              filePath={activePromptFile}
              varReferences={varReferences}
              diagnostics={activePromptDiags}
              focusLine={activePromptFocusLine}
              onJumpFile={onJumpFile}
            />
          </>
        )}
      </div>
    </div>
  );
}
