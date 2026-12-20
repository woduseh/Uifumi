import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import { reorderList } from '../lib/reorder';
import type { DiagnosticFinding, FocusRequest, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { DraftListInput } from './DraftListInput';
import { Select } from './Select';

const FORMATTING_SLOT_OPTIONS = [
  { value: 'main', label: '메인 프롬프트 (main)' },
  { value: 'description', label: '캐릭터 설명 (description)' },
  { value: 'personaPrompt', label: '페르소나 (personaPrompt)' },
  { value: 'lorebook', label: '로어북 (lorebook)' },
  { value: 'chats', label: '대화 이력 (chats)' },
  { value: 'lastChat', label: '마지막 메시지 (lastChat)' },
  { value: 'jailbreak', label: '탈옥/보조 (jailbreak)' },
  { value: 'globalNote', label: '글로벌 노트 (globalNote)' },
  { value: 'authorNote', label: '작가 노트 (authorNote)' },
  { value: 'postEverything', label: '최후 삽입 (postEverything)' },
] as const;

const FORMATTING_SLOT_LABELS: Record<string, string> = Object.fromEntries(
  FORMATTING_SLOT_OPTIONS.map((o) => [o.value, o.label]),
);

interface OverviewEditorProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
}

function parseOptionalNumber(raw: string): number | undefined {
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  const n = Number(trimmed);
  return Number.isFinite(n) ? n : undefined;
}

export function OverviewEditor({
  doc,
  focusRequest,
  findings,
  onChange,
  varReferences,
  onJumpFile,
}: OverviewEditorProps) {
  const isRisup = doc.kind === 'risup';
  const descFile = isRisup ? 'main-prompt.md' : 'description.md';
  const [slotDraft, setSlotDraft] = useState<string>('main');

  const descDiags = useMemo(() => filterFindingsForFile(findings, descFile), [findings, descFile]);
  const jailbreakDiags = useMemo(() => filterFindingsForFile(findings, 'jailbreak.md'), [findings]);
  const personalityDiags = useMemo(
    () => filterFindingsForFile(findings, 'personality.md'),
    [findings],
  );
  const scenarioDiags = useMemo(() => filterFindingsForFile(findings, 'scenario.md'), [findings]);
  const globalNoteDiags = useMemo(
    () => filterFindingsForFile(findings, 'global-note.md'),
    [findings],
  );
  const creatorNotesDiags = useMemo(
    () => filterFindingsForFile(findings, 'creator-notes.md'),
    [findings],
  );
  const exampleMsgDiags = useMemo(
    () => filterFindingsForFile(findings, 'example-message.md'),
    [findings],
  );
  const variablesDiags = useMemo(
    () => filterFindingsForFile(findings, 'variables.txt'),
    [findings],
  );

  const lineFor = (file: string) =>
    focusRequest?.file === file && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

  const formattingOrder = doc.manifest.formatting_order ?? [];

  const updateFormattingOrder = (next: unknown[]) => {
    onChange((p) => ({
      ...p,
      manifest: { ...p.manifest, formatting_order: next },
    }));
  };

  return (
    <div className="sheet-scroll">
      <div className="sheet-inner">
        <section className="sheet-section">
          <h2>
            {isRisup ? '프리셋 기본 설정' : doc.kind === 'risum' ? '모듈 기본 정보' : '캐릭터 개요'}
          </h2>

          {!isRisup ? (
            <div className="form-grid-2">
              <div className="field-row">
                <label htmlFor="ov-creator">제작자</label>
                <input
                  id="ov-creator"
                  className="text-input"
                  value={doc.manifest.creator ?? ''}
                  placeholder="제작자 이름"
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, creator: e.target.value },
                    }))
                  }
                />
              </div>
              <div className="field-row">
                <label htmlFor="ov-version">버전</label>
                <input
                  id="ov-version"
                  className="text-input mono"
                  value={doc.manifest.version ?? ''}
                  placeholder="1.0.0"
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, version: e.target.value },
                    }))
                  }
                />
              </div>
              <div className="field-row" style={{ gridColumn: '1 / -1' }}>
                <label htmlFor="ov-tags">태그 (쉼표 구분)</label>
                <DraftListInput
                  id="ov-tags"
                  values={doc.manifest.tags ?? []}
                  onCommit={(tags) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, tags },
                    }))
                  }
                />
              </div>
              {doc.kind === 'risum' && (
                <>
                  <div className="field-row">
                    <label htmlFor="ov-mod-id">모듈 ID (module_id)</label>
                    <input
                      id="ov-mod-id"
                      className="text-input mono"
                      value={doc.manifest.module_id ?? ''}
                      placeholder="예: my-module-v1"
                      onChange={(e) =>
                        onChange((p) => ({
                          ...p,
                          manifest: {
                            ...p.manifest,
                            module_id: e.target.value.trim() || undefined,
                          },
                        }))
                      }
                    />
                  </div>
                  <div className="field-row">
                    <label htmlFor="ov-mod-ns">네임스페이스 (module_namespace)</label>
                    <input
                      id="ov-mod-ns"
                      className="text-input mono"
                      value={doc.manifest.module_namespace ?? ''}
                      placeholder="선택 사항"
                      onChange={(e) =>
                        onChange((p) => ({
                          ...p,
                          manifest: {
                            ...p.manifest,
                            module_namespace: e.target.value.trim() || undefined,
                          },
                        }))
                      }
                    />
                  </div>
                  <div className="field-row" style={{ gridColumn: '1 / -1' }}>
                    <div className="props-switches">
                      <label className="prop-check">
                        <input
                          type="checkbox"
                          checked={Boolean(doc.manifest.low_level_access)}
                          onChange={(e) =>
                            onChange((p) => ({
                              ...p,
                              manifest: { ...p.manifest, low_level_access: e.target.checked },
                            }))
                          }
                        />
                        <span>Low Level Access (모듈 전역)</span>
                      </label>
                      <label className="prop-check">
                        <input
                          type="checkbox"
                          checked={Boolean(doc.manifest.hide_icon)}
                          onChange={(e) =>
                            onChange((p) => ({
                              ...p,
                              manifest: { ...p.manifest, hide_icon: e.target.checked },
                            }))
                          }
                        />
                        <span>아이콘 숨김 (hide_icon)</span>
                      </label>
                    </div>
                  </div>
                </>
              )}
            </div>
          ) : (
            <>
              <div className="form-grid-2">
                <div className="field-row">
                  <label htmlFor="ov-model">모델 식별자</label>
                  <input
                    id="ov-model"
                    className="text-input mono"
                    value={doc.manifest.ai_model ?? ''}
                    onChange={(e) =>
                      onChange((p) => ({
                        ...p,
                        manifest: { ...p.manifest, ai_model: e.target.value },
                      }))
                    }
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="ov-temp">온도 (Temperature)</label>
                  <input
                    id="ov-temp"
                    type="number"
                    className="text-input"
                    value={doc.manifest.temperature ?? ''}
                    placeholder="80"
                    onChange={(e) =>
                      onChange((p) => ({
                        ...p,
                        manifest: {
                          ...p.manifest,
                          temperature: parseOptionalNumber(e.target.value),
                        },
                      }))
                    }
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="ov-maxctx">최대 컨텍스트</label>
                  <input
                    id="ov-maxctx"
                    type="number"
                    className="text-input"
                    value={doc.manifest.max_context ?? ''}
                    placeholder="4000"
                    onChange={(e) =>
                      onChange((p) => ({
                        ...p,
                        manifest: {
                          ...p.manifest,
                          max_context: parseOptionalNumber(e.target.value),
                        },
                      }))
                    }
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="ov-maxres">최대 응답 토큰</label>
                  <input
                    id="ov-maxres"
                    type="number"
                    className="text-input"
                    value={doc.manifest.max_response ?? ''}
                    placeholder="1000"
                    onChange={(e) =>
                      onChange((p) => ({
                        ...p,
                        manifest: {
                          ...p.manifest,
                          max_response: parseOptionalNumber(e.target.value),
                        },
                      }))
                    }
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="ov-freqpen">빈도 페널티 (Frequency Penalty)</label>
                  <input
                    id="ov-freqpen"
                    type="number"
                    step="0.05"
                    className="text-input"
                    value={doc.manifest.frequency_penalty ?? ''}
                    placeholder="미설정"
                    onChange={(e) =>
                      onChange((p) => ({
                        ...p,
                        manifest: {
                          ...p.manifest,
                          frequency_penalty: parseOptionalNumber(e.target.value),
                        },
                      }))
                    }
                  />
                </div>
                <div className="field-row">
                  <label htmlFor="ov-prespen">존재 페널티 (Presence Penalty)</label>
                  <input
                    id="ov-prespen"
                    type="number"
                    step="0.05"
                    className="text-input"
                    value={doc.manifest.presence_penalty ?? ''}
                    placeholder="미설정"
                    onChange={(e) =>
                      onChange((p) => ({
                        ...p,
                        manifest: {
                          ...p.manifest,
                          presence_penalty: parseOptionalNumber(e.target.value),
                        },
                      }))
                    }
                  />
                </div>
              </div>

              <div className="field-row" style={{ marginTop: 14 }}>
                <div className="field-label-row">
                  <label htmlFor="ov-slot-add">프롬프트 조립 순서 (formatting_order)</label>
                  <span className="field-filename">uifumi.yaml</span>
                </div>
                <div className="field-inline" style={{ flexWrap: 'wrap' }}>
                  <Select
                    id="ov-slot-add"
                    ariaLabel="추가할 프롬프트 슬롯"
                    style={{ width: 'auto', minWidth: 210 }}
                    value={slotDraft}
                    options={FORMATTING_SLOT_OPTIONS}
                    onChange={setSlotDraft}
                  />
                  <button
                    type="button"
                    className="btn-subtle btn-compact"
                    onClick={() => updateFormattingOrder([...formattingOrder, slotDraft])}
                  >
                    <Plus size={14} />
                    <span>슬롯 추가</span>
                  </button>
                </div>
                <div className="recent-list" style={{ marginTop: 6 }}>
                  {formattingOrder.length === 0 ? (
                    <div className="empty-state" style={{ padding: 12 }}>
                      정의된 조립 순서가 없습니다.
                    </div>
                  ) : (
                    formattingOrder.map((slot, idx) => {
                      const rawStr = typeof slot === 'string' ? slot : JSON.stringify(slot);
                      const label = FORMATTING_SLOT_LABELS[rawStr] ?? rawStr;
                      return (
                        <div key={`${rawStr}-${idx}`} className="toggle-row">
                          <span className="doc-kind-text" style={{ width: 28 }}>
                            {idx + 1}
                          </span>
                          <span className="mono" style={{ flex: 1, fontSize: 13 }}>
                            {label}
                          </span>
                          <button
                            type="button"
                            className="icon-mini"
                            aria-label="위로 이동"
                            disabled={idx === 0}
                            onClick={() =>
                              updateFormattingOrder(
                                reorderList(formattingOrder, idx, idx - 1, 'before').next,
                              )
                            }
                          >
                            <ArrowUp size={13} />
                          </button>
                          <button
                            type="button"
                            className="icon-mini"
                            aria-label="아래로 이동"
                            disabled={idx === formattingOrder.length - 1}
                            onClick={() =>
                              updateFormattingOrder(
                                reorderList(formattingOrder, idx, idx + 1, 'after').next,
                              )
                            }
                          >
                            <ArrowDown size={13} />
                          </button>
                          <button
                            type="button"
                            className="icon-mini"
                            aria-label="슬롯 삭제"
                            onClick={() =>
                              updateFormattingOrder(formattingOrder.filter((_, i) => i !== idx))
                            }
                          >
                            <Trash2 size={13} />
                          </button>
                        </div>
                      );
                    })
                  )}
                </div>
              </div>
            </>
          )}
        </section>

        <section className="sheet-section">
          <div className="field-row">
            <div className="field-label-row">
              <label>{isRisup ? '메인 프롬프트' : '설명'}</label>
              <span className="field-filename">{descFile}</span>
            </div>
            <CodeEditor
              docKey={`${doc.workspace_dir}:description`}
              value={doc.description}
              onChange={(val) => onChange((p) => ({ ...p, description: val }))}
              prose
              bordered
              filePath={descFile}
              varReferences={varReferences}
              diagnostics={descDiags}
              focusLine={lineFor(descFile)}
              onJumpFile={onJumpFile}
            />
          </div>

          {doc.kind === 'charx' && (
            <>
              <div className="field-row">
                <div className="field-label-row">
                  <label>성격 (선택)</label>
                  <span className="field-filename">personality.md</span>
                </div>
                <CodeEditor
                  docKey={`${doc.workspace_dir}:personality`}
                  value={doc.personality}
                  onChange={(val) => onChange((p) => ({ ...p, personality: val }))}
                  prose
                  bordered
                  filePath="personality.md"
                  varReferences={varReferences}
                  diagnostics={personalityDiags}
                  focusLine={lineFor('personality.md')}
                  onJumpFile={onJumpFile}
                  placeholderText="비워 두면 디스크에 personality.md 파일을 생성하지 않습니다."
                />
              </div>

              <div className="field-row">
                <div className="field-label-row">
                  <label>시나리오 (선택)</label>
                  <span className="field-filename">scenario.md</span>
                </div>
                <CodeEditor
                  docKey={`${doc.workspace_dir}:scenario`}
                  value={doc.scenario}
                  onChange={(val) => onChange((p) => ({ ...p, scenario: val }))}
                  prose
                  bordered
                  filePath="scenario.md"
                  varReferences={varReferences}
                  diagnostics={scenarioDiags}
                  focusLine={lineFor('scenario.md')}
                  onJumpFile={onJumpFile}
                  placeholderText="비워 두면 디스크에 scenario.md 파일을 생성하지 않습니다."
                />
              </div>
            </>
          )}

          {isRisup && (
            <div className="field-row">
              <div className="field-label-row">
                <label>보조 / 탈옥 프롬프트</label>
                <span className="field-filename">jailbreak.md</span>
              </div>
              <CodeEditor
                docKey={`${doc.workspace_dir}:jailbreak`}
                value={doc.first_message}
                onChange={(val) => onChange((p) => ({ ...p, first_message: val }))}
                prose
                bordered
                filePath="jailbreak.md"
                varReferences={varReferences}
                diagnostics={jailbreakDiags}
                focusLine={lineFor('jailbreak.md')}
                onJumpFile={onJumpFile}
              />
            </div>
          )}

          {doc.kind !== 'risum' && (
            <div className="field-row">
              <div className="field-label-row">
                <label>글로벌 노트</label>
                <span className="field-filename">global-note.md</span>
              </div>
              <CodeEditor
                docKey={`${doc.workspace_dir}:global-note`}
                value={doc.global_note}
                onChange={(val) => onChange((p) => ({ ...p, global_note: val }))}
                prose
                bordered
                filePath="global-note.md"
                varReferences={varReferences}
                diagnostics={globalNoteDiags}
                focusLine={lineFor('global-note.md')}
                onJumpFile={onJumpFile}
              />
            </div>
          )}
        </section>

        {doc.kind !== 'risup' && (
          <section className="sheet-section">
            <div className="field-row">
              <div className="field-label-row">
                <label>기본 변수</label>
                <span className="field-filename">variables.txt</span>
              </div>
              <CodeEditor
                docKey={`${doc.workspace_dir}:variables`}
                value={doc.variables}
                onChange={(val) => onChange((p) => ({ ...p, variables: val }))}
                language="plain"
                bordered
                filePath="variables.txt"
                diagnostics={variablesDiags}
                focusLine={lineFor('variables.txt')}
                onJumpFile={onJumpFile}
                placeholderText="key=value 형식으로 한 줄에 하나씩 입력합니다."
              />
            </div>

            {doc.kind === 'charx' && (
              <>
                <div className="field-row">
                  <div className="field-label-row">
                    <label>대사 예시</label>
                    <span className="field-filename">example-message.md</span>
                  </div>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:example-message`}
                    value={doc.example_message}
                    onChange={(val) => onChange((p) => ({ ...p, example_message: val }))}
                    prose
                    bordered
                    filePath="example-message.md"
                    varReferences={varReferences}
                    diagnostics={exampleMsgDiags}
                    focusLine={lineFor('example-message.md')}
                    onJumpFile={onJumpFile}
                    placeholderText="캐릭터의 말투나 예시 대화(<START> 등)를 입력합니다."
                  />
                </div>

                <div className="field-row">
                  <div className="field-label-row">
                    <label>제작자 노트</label>
                    <span className="field-filename">creator-notes.md</span>
                  </div>
                  <CodeEditor
                    docKey={`${doc.workspace_dir}:creator-notes`}
                    value={doc.creator_notes}
                    onChange={(val) => onChange((p) => ({ ...p, creator_notes: val }))}
                    prose
                    bordered
                    filePath="creator-notes.md"
                    diagnostics={creatorNotesDiags}
                    focusLine={lineFor('creator-notes.md')}
                    onJumpFile={onJumpFile}
                  />
                </div>
              </>
            )}
          </section>
        )}
      </div>
    </div>
  );
}
