import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { type ToggleItem, parseToggleLines, serializeToggleLines } from '../lib/toggle-model';
import type { FocusRequest, PromptBlockItem, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { DraftListInput } from './DraftListInput';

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

interface RisupStudioProps {
  doc: WorkspaceDocument;
  mode: 'prompts' | 'toggles';
  focusRequest?: FocusRequest | null;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

export function RisupStudio({
  doc,
  mode,
  focusRequest,
  onChange,
  varReferences,
  onJumpFile,
}: RisupStudioProps) {
  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState(0);
  const [toggleMode, setToggleMode] = useState<'visual' | 'raw'>('visual');
  const lastFocusNonceRef = useRef<number | null>(null);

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

  if (mode === 'toggles') {
    return (
      <div className="sheet-scroll">
        <div className="sheet-inner">
          <div className="welcome-tabs-row">
            <h2>커스텀 토글 및 기본 변수</h2>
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
            />
          )}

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
        </div>
      </div>
    );
  }

  const active = doc.prompts[selectedIdx] ?? null;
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

  const removePrompt = (idx: number) => {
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
  };

  return (
    <div className="master-detail">
      <div className="master-list">
        <div className="master-toolbar">
          <input
            aria-label="프롬프트 블록 검색"
            className="text-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="블록 이름, 타입, 본문 검색"
          />
          <button type="button" className="btn-subtle" onClick={addPrompt}>
            <Plus size={15} />
            <span>프롬프트 블록 추가</span>
          </button>
        </div>

        <div className="master-items">
          {visiblePrompts.map(({ item, index }) => (
            <div
              key={item.id || item.file_path || `prompt-${index}`}
              className={`list-item${selectedIdx === index ? ' selected' : ''}`}
              onClick={() => setSelectedIdx(index)}
            >
              <div className="list-item-main">
                <span className="list-item-title">
                  {item.name || PROMPT_TYPE_LABELS[item.type] || item.type}
                </span>
                <span className="list-item-sub">
                  {PROMPT_TYPE_LABELS[item.type] ?? item.type}
                  {item.role ? ` / ${item.role}` : ''}
                </span>
              </div>
              <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                <button
                  type="button"
                  className="icon-mini"
                  aria-label="위로 이동"
                  onClick={() => movePrompt(index, -1)}
                >
                  <ArrowUp size={14} />
                </button>
                <button
                  type="button"
                  className="icon-mini"
                  aria-label="아래로 이동"
                  onClick={() => movePrompt(index, 1)}
                >
                  <ArrowDown size={14} />
                </button>
                <button
                  type="button"
                  className="icon-mini"
                  aria-label="삭제"
                  onClick={() => removePrompt(index)}
                >
                  <Trash2 size={14} />
                </button>
              </div>
            </div>
          ))}
        </div>
      </div>

      <div className="detail-pane">
        {!active ? (
          <div className="empty-state">편집할 프롬프트 블록을 선택해 주세요.</div>
        ) : (
          <>
            <div className="detail-header">
              <h2>{active.name || PROMPT_TYPE_LABELS[active.type] || active.type}</h2>
              {active.file_path && <span className="doc-kind-text">{active.file_path}</span>}
            </div>

            <div className="props-panel">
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
                <select
                  id="pr-type"
                  className="select-input"
                  value={active.type}
                  onChange={(e) => updateActive({ type: e.target.value })}
                >
                  {Object.entries(PROMPT_TYPE_LABELS).map(([k, label]) => (
                    <option key={k} value={k}>
                      {label} ({k})
                    </option>
                  ))}
                </select>
              </div>
              <div className="field-row">
                <label htmlFor="pr-role">역할 (Role)</label>
                <select
                  id="pr-role"
                  className="select-input"
                  value={active.role ?? 'system'}
                  onChange={(e) => updateActive({ role: e.target.value })}
                >
                  <option value="system">system</option>
                  <option value="user">user</option>
                  <option value="bot">bot</option>
                </select>
              </div>
              <div className="field-row">
                <label htmlFor="pr-type2">세부 분류 (type2)</label>
                <select
                  id="pr-type2"
                  className="select-input"
                  value={active.type2 ?? 'normal'}
                  onChange={(e) => updateActive({ type2: e.target.value })}
                >
                  <option value="normal">normal</option>
                  <option value="main">main</option>
                  <option value="globalNote">globalNote</option>
                </select>
              </div>
            </div>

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
              varReferences={varReferences}
              onJumpFile={onJumpFile}
            />
          </>
        )}
      </div>
    </div>
  );
}
