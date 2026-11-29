import { ArrowDown, ArrowUp, Plus, SplitSquareHorizontal, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type {
  FocusRequest,
  LuaTriggerItem,
  RegexItem,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { LuaTriggerPane } from './LuaTriggerPane';
import { RegexRulePane } from './RegexRulePane';

interface ScriptsStudioProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

export function ScriptsStudio({
  doc,
  focusRequest,
  onChange,
  varReferences,
  onJumpFile,
}: ScriptsStudioProps) {
  const hasLua = doc.kind !== 'risup';
  const [subTab, setSubTab] = useState<'regex' | 'lua'>(
    hasLua && doc.lua_triggers.length > 0 ? 'lua' : 'regex',
  );
  const [selectedLua, setSelectedLua] = useState(0);
  const [selectedRegex, setSelectedRegex] = useState(0);
  const lastFocusNonceRef = useRef<number | null>(null);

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

  const removeLua = (idx: number) => {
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

  const removeRegex = (idx: number) => {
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
  };

  const updateActiveRegex = (patch: Partial<RegexItem>) => {
    onChange((p) => ({
      ...p,
      regex_scripts: p.regex_scripts.map((r, i) => (i === selectedRegex ? { ...r, ...patch } : r)),
    }));
  };

  return (
    <div className="master-detail">
      <div className="master-list">
        <div className="master-toolbar">
          {hasLua && (
            <div className="segmented" role="tablist" aria-label="스크립트 종류">
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={subTab === 'lua'}
                onClick={() => setSubTab('lua')}
              >
                Lua ({doc.lua_triggers.length})
              </button>
              <button
                type="button"
                role="tab"
                className="segmented-item"
                aria-selected={subTab === 'regex'}
                onClick={() => setSubTab('regex')}
              >
                정규식 ({doc.regex_scripts.length})
              </button>
            </div>
          )}
          {subTab === 'lua' ? (
            <div className="master-toolbar-row">
              <button type="button" className="btn-subtle" onClick={() => addLuaTrigger(false)}>
                <Plus size={15} />
                <span>Lua 트리거</span>
              </button>
              {activeLua && (
                <button
                  type="button"
                  className="btn-ghost"
                  title="현재 트리거에 코드 섹션 분할 추가"
                  onClick={() => addLuaTrigger(true)}
                >
                  <SplitSquareHorizontal size={14} />
                  <span>섹션</span>
                </button>
              )}
            </div>
          ) : (
            <button type="button" className="btn-subtle" onClick={addRegex}>
              <Plus size={15} />
              <span>정규식 추가</span>
            </button>
          )}
        </div>

        <div className="master-items">
          {subTab === 'lua'
            ? doc.lua_triggers.map((sec, idx) => (
                <div
                  key={sec.id || sec.file_path || `lua-${idx}`}
                  className={`list-item${selectedLua === idx ? ' selected' : ''}`}
                  onClick={() => setSelectedLua(idx)}
                >
                  <div className="list-item-main">
                    <span className="list-item-title">{sec.name || '(이름 없음)'}</span>
                    <span className="list-item-sub">
                      {sec.event}
                      {sec.low_level_access ? ' · LLA' : ''} · {sec.content.split('\n').length}줄
                    </span>
                  </div>
                  <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="위로 이동"
                      onClick={() => moveLua(idx, -1)}
                    >
                      <ArrowUp size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="아래로 이동"
                      onClick={() => moveLua(idx, 1)}
                    >
                      <ArrowDown size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="삭제"
                      onClick={() => removeLua(idx)}
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                </div>
              ))
            : doc.regex_scripts.map((rule, idx) => (
                <div
                  key={rule.id || rule.file_path || `rx-${idx}`}
                  className={`list-item${selectedRegex === idx ? ' selected' : ''}`}
                  onClick={() => setSelectedRegex(idx)}
                >
                  <div className="list-item-main">
                    <span className="list-item-title">{rule.comment || '(이름 없음)'}</span>
                    <span className="list-item-sub">{rule.type}</span>
                  </div>
                  <div className="list-item-actions" onClick={(e) => e.stopPropagation()}>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="위로 이동"
                      onClick={() => moveRegex(idx, -1)}
                    >
                      <ArrowUp size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="아래로 이동"
                      onClick={() => moveRegex(idx, 1)}
                    >
                      <ArrowDown size={14} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      aria-label="삭제"
                      onClick={() => removeRegex(idx)}
                    >
                      <Trash2 size={14} />
                    </button>
                  </div>
                </div>
              ))}
        </div>
      </div>

      <div className="detail-pane">
        {subTab === 'lua' ? (
          activeLua ? (
            <LuaTriggerPane doc={doc} activeLua={activeLua} onUpdate={updateActiveLua} />
          ) : (
            <div className="empty-state">
              Lua 트리거가 없습니다. 왼쪽에서 새 트리거를 추가해 주세요.
            </div>
          )
        ) : activeRegex ? (
          <RegexRulePane
            doc={doc}
            activeRegex={activeRegex}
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
