import {
  ArrowDown,
  ArrowUp,
  GripVertical,
  Plus,
  SplitSquareHorizontal,
  Trash2,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useResizablePane } from '../hooks/useResizablePane';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import { remapSelectedIndex, reorderList } from '../lib/reorder';
import type {
  DiagnosticFinding,
  FocusRequest,
  LuaTriggerItem,
  RegexItem,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { LuaTriggerPane } from './LuaTriggerPane';
import { RegexRulePane } from './RegexRulePane';
import { ResizeHandle } from './ResizeHandle';

interface ScriptsStudioProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
  onNotifyUndo?: (text: string, onUndo: () => void) => void;
}

export function ScriptsStudio({
  doc,
  focusRequest,
  findings,
  onChange,
  varReferences,
  onJumpFile,
  onNotifyUndo,
}: ScriptsStudioProps) {
  const hasLua = doc.kind !== 'risup';
  const [subTab, setSubTab] = useState<'regex' | 'lua'>(
    hasLua && doc.lua_triggers.length > 0 ? 'lua' : 'regex',
  );
  const [selectedLua, setSelectedLua] = useState(0);
  const [selectedRegex, setSelectedRegex] = useState(0);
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
    if (!hasLua && subTab === 'lua') {
      setSubTab('regex');
    }
  }, [hasLua, subTab]);

  useEffect(() => {
    if (!focusRequest || focusRequest.nonce === lastFocusNonceRef.current) return;
    const luaIdx = doc.lua_triggers.findIndex((item) => item.file_path === focusRequest.file);
    if (luaIdx >= 0 && hasLua) {
      lastFocusNonceRef.current = focusRequest.nonce;
      setSubTab('lua');
      setSelectedLua(luaIdx);
      return;
    }
    const rxIdx = doc.regex_scripts.findIndex((item) => item.file_path === focusRequest.file);
    if (rxIdx >= 0) {
      lastFocusNonceRef.current = focusRequest.nonce;
      setSubTab('regex');
      setSelectedRegex(rxIdx);
    }
  }, [focusRequest, doc.lua_triggers, doc.regex_scripts, hasLua]);

  const activeLua = doc.lua_triggers[selectedLua] ?? null;
  const activeRegex = doc.regex_scripts[selectedRegex] ?? null;

  const activeLuaFile = activeLua
    ? activeLua.file_path || `scripts/lua/${activeLua.name || `script_${selectedLua + 1}`}.lua`
    : '';
  const activeRegexFile = activeRegex ? activeRegex.file_path : '';

  const luaDiags = useMemo(
    () => filterFindingsForFile(findings, activeLuaFile),
    [findings, activeLuaFile],
  );
  const regexDiags = useMemo(
    () => filterFindingsForFile(findings, activeRegexFile),
    [findings, activeRegexFile],
  );

  const luaFocusLine =
    focusRequest && activeLuaFile && focusRequest.file === activeLuaFile && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;
  const regexFocusLine =
    focusRequest && activeRegexFile && focusRequest.file === activeRegexFile && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

  const addLuaTrigger = (shareCurrentTrigger: boolean) => {
    const uid = crypto.randomUUID().slice(0, 8);
    const current = doc.lua_triggers[selectedLua];
    const nextIdx = doc.lua_triggers.length;
    const triggerId =
      shareCurrentTrigger && current ? current.trigger_id || current.id : `trig_${uid}`;
    const next: LuaTriggerItem = {
      id: `lua_${uid}`,
      file_path: '',
      name: shareCurrentTrigger ? `section_${nextIdx + 1}` : `trigger_${nextIdx + 1}`,
      event: shareCurrentTrigger && current ? current.event : 'start',
      trigger_id: triggerId,
      low_level_access: shareCurrentTrigger && current ? current.low_level_access : false,
      content: '',
    };
    onChange((prev) => ({
      ...prev,
      lua_triggers: [...prev.lua_triggers, next],
    }));
    setSelectedLua(nextIdx);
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
    setSelectedLua((cur) => (cur === idx ? target : cur === target ? idx : cur));
  };

  const dropLua = (targetIndex: number, pos: 'before' | 'after') => {
    if (dragIdx === null || dragIdx === targetIndex) {
      setDragIdx(null);
      setDropTarget(null);
      return;
    }
    const { next, insertedIndex } = reorderList(doc.lua_triggers, dragIdx, targetIndex, pos);
    onChange((prev) => ({ ...prev, lua_triggers: next }));
    setSelectedLua((cur) => remapSelectedIndex(cur, dragIdx, insertedIndex));
    setDragIdx(null);
    setDropTarget(null);
  };

  const removeLua = (idx: number) => {
    const removed = doc.lua_triggers[idx];
    if (!removed) return;
    const nextLen = doc.lua_triggers.length - 1;
    onChange((prev) => ({
      ...prev,
      lua_triggers: prev.lua_triggers.filter((_, i) => i !== idx),
    }));
    setSelectedLua((cur) => {
      if (nextLen <= 0) return 0;
      if (cur === idx) return Math.min(idx, nextLen - 1);
      if (cur > idx) return cur - 1;
      return cur;
    });
    onNotifyUndo?.(
      `Lua 트리거 '${removed.name || `script_${idx + 1}`}'을(를) 삭제했습니다.`,
      () => {
        onChange((prev) => {
          const copy = [...prev.lua_triggers];
          copy.splice(Math.min(idx, copy.length), 0, removed);
          return { ...prev, lua_triggers: copy };
        });
        setSelectedLua(idx);
      },
    );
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

  const addRegex = () => {
    const nextIdx = doc.regex_scripts.length;
    const item: RegexItem = {
      id: `rx_${crypto.randomUUID().slice(0, 8)}`,
      file_path: '',
      comment: '새 정규식 규칙',
      type: 'editdisplay',
      flag: 'g',
      able_flag: false,
      in: '',
      out: '',
    };
    onChange((prev) => ({
      ...prev,
      regex_scripts: [...prev.regex_scripts, item],
    }));
    setSelectedRegex(nextIdx);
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
    setSelectedRegex((cur) => (cur === idx ? target : cur === target ? idx : cur));
  };

  const dropRegex = (targetIndex: number, pos: 'before' | 'after') => {
    if (dragIdx === null || dragIdx === targetIndex) {
      setDragIdx(null);
      setDropTarget(null);
      return;
    }
    const { next, insertedIndex } = reorderList(doc.regex_scripts, dragIdx, targetIndex, pos);
    onChange((prev) => ({ ...prev, regex_scripts: next }));
    setSelectedRegex((cur) => remapSelectedIndex(cur, dragIdx, insertedIndex));
    setDragIdx(null);
    setDropTarget(null);
  };

  const removeRegex = (idx: number) => {
    const removed = doc.regex_scripts[idx];
    if (!removed) return;
    const nextLen = doc.regex_scripts.length - 1;
    onChange((prev) => ({
      ...prev,
      regex_scripts: prev.regex_scripts.filter((_, i) => i !== idx),
    }));
    setSelectedRegex((cur) => {
      if (nextLen <= 0) return 0;
      if (cur === idx) return Math.min(idx, nextLen - 1);
      if (cur > idx) return cur - 1;
      return cur;
    });
    onNotifyUndo?.(`정규식 규칙 '${removed.comment || '이름 없음'}'을(를) 삭제했습니다.`, () => {
      onChange((prev) => {
        const copy = [...prev.regex_scripts];
        copy.splice(Math.min(idx, copy.length), 0, removed);
        return { ...prev, regex_scripts: copy };
      });
      setSelectedRegex(idx);
    });
  };

  const updateActiveRegex = (patch: Partial<RegexItem>) => {
    onChange((p) => ({
      ...p,
      regex_scripts: p.regex_scripts.map((r, i) => (i === selectedRegex ? { ...r, ...patch } : r)),
    }));
  };

  return (
    <div className="master-detail">
      <div className="master-list" style={{ width: masterPane.width }}>
        <div className="master-toolbar">
          {hasLua && (
            <div className="segmented full-width" role="tablist" aria-label="스크립트 종류">
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={subTab === 'lua'}
                onClick={() => {
                  setSubTab('lua');
                  setDragIdx(null);
                  setDropTarget(null);
                }}
              >
                Lua ({doc.lua_triggers.length})
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={subTab === 'regex'}
                onClick={() => {
                  setSubTab('regex');
                  setDragIdx(null);
                  setDropTarget(null);
                }}
              >
                정규식 ({doc.regex_scripts.length})
              </button>
            </div>
          )}
          {subTab === 'lua' ? (
            <div className="master-toolbar-row">
              <button
                type="button"
                className="btn-subtle btn-grow"
                onClick={() => addLuaTrigger(false)}
              >
                <Plus size={15} />
                <span>Lua 트리거</span>
              </button>
              {activeLua && (
                <button
                  type="button"
                  className="btn-subtle"
                  title="현재 트리거에 코드 섹션 분할 추가"
                  onClick={() => addLuaTrigger(true)}
                >
                  <SplitSquareHorizontal size={14} />
                  <span>섹션</span>
                </button>
              )}
            </div>
          ) : (
            <button
              type="button"
              className="btn-subtle"
              style={{ width: '100%' }}
              onClick={addRegex}
            >
              <Plus size={15} />
              <span>정규식 추가</span>
            </button>
          )}
        </div>

        <div className="master-items">
          {subTab === 'lua'
            ? doc.lua_triggers.map((sec, idx) => {
                const dropClass =
                  dropTarget?.index === idx
                    ? dropTarget.pos === 'before'
                      ? ' drop-before'
                      : ' drop-after'
                    : '';
                return (
                  <div
                    key={sec.id || sec.file_path || `lua-${idx}`}
                    draggable
                    className={`list-item${selectedLua === idx ? ' selected' : ''}${dragIdx === idx ? ' dragging' : ''}${dropClass}`}
                    onClick={() => setSelectedLua(idx)}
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
                      if (dropTarget) dropLua(dropTarget.index, dropTarget.pos);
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
                      aria-current={selectedLua === idx ? 'true' : undefined}
                      onClick={(e) => {
                        e.stopPropagation();
                        setSelectedLua(idx);
                      }}
                    >
                      <span className="list-item-title">{sec.name || '(이름 없음)'}</span>
                      <span className="list-item-sub">
                        {sec.event}
                        {sec.low_level_access ? ' · LLA' : ''} · {sec.content.split('\n').length}줄
                      </span>
                    </button>
                    <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        className="icon-mini"
                        aria-label="위로 이동"
                        disabled={idx === 0}
                        onClick={() => moveLua(idx, -1)}
                      >
                        <ArrowUp size={14} />
                      </button>
                      <button
                        type="button"
                        className="icon-mini"
                        aria-label="아래로 이동"
                        disabled={idx === doc.lua_triggers.length - 1}
                        onClick={() => moveLua(idx, 1)}
                      >
                        <ArrowDown size={14} />
                      </button>
                      <button
                        type="button"
                        className="icon-mini danger"
                        aria-label="삭제"
                        onClick={() => removeLua(idx)}
                      >
                        <Trash2 size={14} />
                      </button>
                    </div>
                  </div>
                );
              })
            : doc.regex_scripts.map((rule, idx) => {
                const dropClass =
                  dropTarget?.index === idx
                    ? dropTarget.pos === 'before'
                      ? ' drop-before'
                      : ' drop-after'
                    : '';
                return (
                  <div
                    key={rule.id || rule.file_path || `rx-${idx}`}
                    draggable
                    className={`list-item${selectedRegex === idx ? ' selected' : ''}${dragIdx === idx ? ' dragging' : ''}${dropClass}`}
                    onClick={() => setSelectedRegex(idx)}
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
                      if (dropTarget) dropRegex(dropTarget.index, dropTarget.pos);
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
                      aria-current={selectedRegex === idx ? 'true' : undefined}
                      onClick={(e) => {
                        e.stopPropagation();
                        setSelectedRegex(idx);
                      }}
                    >
                      <span className="list-item-title">{rule.comment || '(이름 없음)'}</span>
                      <span className="list-item-sub">{rule.type}</span>
                    </button>
                    <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                      <button
                        type="button"
                        className="icon-mini"
                        aria-label="위로 이동"
                        disabled={idx === 0}
                        onClick={() => moveRegex(idx, -1)}
                      >
                        <ArrowUp size={14} />
                      </button>
                      <button
                        type="button"
                        className="icon-mini"
                        aria-label="아래로 이동"
                        disabled={idx === doc.regex_scripts.length - 1}
                        onClick={() => moveRegex(idx, 1)}
                      >
                        <ArrowDown size={14} />
                      </button>
                      <button
                        type="button"
                        className="icon-mini danger"
                        aria-label="삭제"
                        onClick={() => removeRegex(idx)}
                      >
                        <Trash2 size={14} />
                      </button>
                    </div>
                  </div>
                );
              })}
        </div>
      </div>

      <ResizeHandle label="스크립트 목록 폭 조절" {...masterPane.handleProps} />

      <div className="detail-pane">
        {subTab === 'lua' ? (
          activeLua ? (
            <LuaTriggerPane
              key={`${doc.workspace_dir}:lua:${activeLua.id || activeLua.file_path || selectedLua}`}
              doc={doc}
              activeLua={activeLua}
              diagnostics={luaDiags}
              focusLine={luaFocusLine}
              onUpdate={updateActiveLua}
            />
          ) : (
            <div className="empty-state">
              Lua 트리거가 없습니다. 왼쪽에서 새 트리거를 추가해 주세요.
            </div>
          )
        ) : activeRegex ? (
          <RegexRulePane
            key={`${doc.workspace_dir}:rx:${activeRegex.id || activeRegex.file_path || selectedRegex}`}
            doc={doc}
            activeRegex={activeRegex}
            diagnostics={regexDiags}
            focusLine={regexFocusLine}
            onUpdate={updateActiveRegex}
            varReferences={varReferences}
            onJumpFile={onJumpFile}
          />
        ) : (
          <div className="empty-state">
            정규식 규칙이 없습니다. 왼쪽에서 새 규칙을 추가해 주세요.
          </div>
        )}
      </div>
    </div>
  );
}
