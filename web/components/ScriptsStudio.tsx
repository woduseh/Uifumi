import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import type { RegexItem, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';

interface ScriptsStudioProps {
  doc: WorkspaceDocument;
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string) => void;
}

export function ScriptsStudio({ doc, onChange, varReferences, onJumpFile }: ScriptsStudioProps) {
  const hasLua = doc.kind !== 'risup';
  const [subTab, setSubTab] = useState<'regex' | 'lua'>(
    hasLua && doc.lua_sections.length > 0 ? 'lua' : 'regex',
  );
  const [selectedLua, setSelectedLua] = useState(0);
  const [selectedRegex, setSelectedRegex] = useState(0);
  const [testInput, setTestInput] = useState('');

  const activeLua = doc.lua_sections[selectedLua] ?? null;
  const activeRegex = doc.regex_scripts[selectedRegex] ?? null;

  const regexTestResult = useMemo(() => {
    if (!activeRegex || !activeRegex.in) return testInput;
    try {
      const flags = activeRegex.flag.includes('g') ? activeRegex.flag : `${activeRegex.flag}g`;
      const re = new RegExp(activeRegex.in, flags.replace(/[^gimsuvy]/g, ''));
      return testInput.replace(re, activeRegex.out);
    } catch (err) {
      return `정규식 오류: ${err instanceof Error ? err.message : String(err)}`;
    }
  }, [activeRegex, testInput]);

  const addLua = () => {
    onChange((prev) => {
      const lua_sections = [
        ...prev.lua_sections,
        { name: `section_${prev.lua_sections.length + 1}`, content: '' },
      ];
      setSelectedLua(lua_sections.length - 1);
      return { ...prev, lua_sections };
    });
  };

  const addRegex = () => {
    onChange((prev) => {
      const regex_scripts: RegexItem[] = [
        ...prev.regex_scripts,
        {
          file_path: '',
          comment: '새 정규식 규칙',
          type: 'editdisplay',
          flag: 'g',
          able_flag: false,
          in: '',
          out: '',
        },
      ];
      setSelectedRegex(regex_scripts.length - 1);
      return { ...prev, regex_scripts };
    });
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
    setSelectedRegex(target);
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
                Lua ({doc.lua_sections.length})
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
          <button
            type="button"
            className="btn-subtle"
            onClick={subTab === 'lua' ? addLua : addRegex}
          >
            <Plus size={15} />
            <span>{subTab === 'lua' ? 'Lua 섹션 추가' : '정규식 추가'}</span>
          </button>
        </div>

        <div className="master-items">
          {subTab === 'lua'
            ? doc.lua_sections.map((sec, idx) => (
                <div
                  key={`${sec.name}-${idx}`}
                  className={`list-item${selectedLua === idx ? ' selected' : ''}`}
                  onClick={() => setSelectedLua(idx)}
                >
                  <div className="list-item-main">
                    <span className="list-item-title">{sec.name}</span>
                    <span className="list-item-sub">{sec.content.split('\n').length}줄</span>
                  </div>
                  <button
                    type="button"
                    className="icon-mini"
                    aria-label="삭제"
                    onClick={(e) => {
                      e.stopPropagation();
                      onChange((p) => ({
                        ...p,
                        lua_sections: p.lua_sections.filter((_, i) => i !== idx),
                      }));
                    }}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              ))
            : doc.regex_scripts.map((rule, idx) => (
                <div
                  key={`${rule.comment}-${idx}`}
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
                      onClick={() =>
                        onChange((p) => ({
                          ...p,
                          regex_scripts: p.regex_scripts.filter((_, i) => i !== idx),
                        }))
                      }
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
            <>
              <div className="detail-header">
                <input
                  aria-label="Lua 섹션 이름"
                  className="text-input"
                  style={{ maxWidth: 320 }}
                  value={activeLua.name}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      lua_sections: p.lua_sections.map((s, i) =>
                        i === selectedLua ? { ...s, name: e.target.value } : s,
                      ),
                    }))
                  }
                />
              </div>
              <CodeEditor
                docKey={`${doc.workspace_dir}:lua:${selectedLua}`}
                value={activeLua.content}
                onChange={(val) =>
                  onChange((p) => ({
                    ...p,
                    lua_sections: p.lua_sections.map((s, i) =>
                      i === selectedLua ? { ...s, content: val } : s,
                    ),
                  }))
                }
                language="lua"
              />
            </>
          ) : (
            <div className="empty-state">
              Lua 섹션이 없습니다. 왼쪽에서 새 섹션을 추가해 주세요.
            </div>
          )
        ) : activeRegex ? (
          <>
            <div className="props-panel">
              <div className="field-row">
                <label htmlFor="rx-comment">규칙 이름</label>
                <input
                  id="rx-comment"
                  className="text-input"
                  value={activeRegex.comment}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, comment: e.target.value } : r,
                      ),
                    }))
                  }
                />
              </div>
              <div className="field-row">
                <label htmlFor="rx-type">적용 시점</label>
                <select
                  id="rx-type"
                  className="select-input"
                  value={activeRegex.type}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, type: e.target.value } : r,
                      ),
                    }))
                  }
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
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      regex_scripts: p.regex_scripts.map((r, i) =>
                        i === selectedRegex ? { ...r, flag: e.target.value } : r,
                      ),
                    }))
                  }
                  placeholder="예: gs"
                />
              </div>
            </div>

            <div className="sheet-scroll" style={{ padding: '14px 18px' }}>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
                <div className="field-row">
                  <label>찾을 정규식 패턴 (IN)</label>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:rx-in:${selectedRegex}`}
                    value={activeRegex.in}
                    onChange={(val) =>
                      onChange((p) => ({
                        ...p,
                        regex_scripts: p.regex_scripts.map((r, i) =>
                          i === selectedRegex ? { ...r, in: val } : r,
                        ),
                      }))
                    }
                    language="plain"
                    bordered
                  />
                </div>
                <div className="field-row">
                  <label>치환할 결과 템플릿 (OUT)</label>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:rx-out:${selectedRegex}`}
                    value={activeRegex.out}
                    onChange={(val) =>
                      onChange((p) => ({
                        ...p,
                        regex_scripts: p.regex_scripts.map((r, i) =>
                          i === selectedRegex ? { ...r, out: val } : r,
                        ),
                      }))
                    }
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
                <label htmlFor="rx-test-in">실시간 정규식 테스트 입력</label>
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
        ) : (
          <div className="empty-state">
            정규식 규칙이 없습니다. 왼쪽에서 새 규칙을 추가해 주세요.
          </div>
        )}
      </div>
    </div>
  );
}
