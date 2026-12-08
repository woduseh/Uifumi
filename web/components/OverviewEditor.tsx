import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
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
  const [showProfilesJson, setShowProfilesJson] = useState(
    () => doc.illustration_profiles !== undefined,
  );
  const [profilesDraft, setProfilesDraft] = useState(() =>
    doc.illustration_profiles !== undefined
      ? JSON.stringify(doc.illustration_profiles, null, 2)
      : '',
  );
  const [profilesErr, setProfilesErr] = useState<string | null>(null);
  const [showGuideJson, setShowGuideJson] = useState(() => doc.translation_guide !== undefined);
  const [guideDraft, setGuideDraft] = useState(() =>
    doc.translation_guide !== undefined ? JSON.stringify(doc.translation_guide, null, 2) : '',
  );
  const [guideErr, setGuideErr] = useState<string | null>(null);

  const profilesSyncKey = `${doc.workspace_dir}\0${doc.illustration_profiles !== undefined ? JSON.stringify(doc.illustration_profiles, null, 2) : ''}`;
  const guideSyncKey = `${doc.workspace_dir}\0${doc.translation_guide !== undefined ? JSON.stringify(doc.translation_guide, null, 2) : ''}`;

  useEffect(() => {
    const sep = profilesSyncKey.indexOf('\0');
    const serialized = sep >= 0 ? profilesSyncKey.slice(sep + 1) : '';
    setProfilesDraft(serialized);
    setProfilesErr(null);
    setShowProfilesJson(serialized.length > 0);
  }, [profilesSyncKey]);

  useEffect(() => {
    const sep = guideSyncKey.indexOf('\0');
    const serialized = sep >= 0 ? guideSyncKey.slice(sep + 1) : '';
    setGuideDraft(serialized);
    setGuideErr(null);
    setShowGuideJson(serialized.length > 0);
  }, [guideSyncKey]);

  useEffect(() => {
    if (focusRequest?.file === 'illustration-profiles.json') {
      setShowProfilesJson(true);
    } else if (focusRequest?.file === 'translation-guide.json') {
      setShowGuideJson(true);
    }
  }, [focusRequest]);

  const descDiags = useMemo(() => filterFindingsForFile(findings, descFile), [findings, descFile]);
  const jailbreakDiags = useMemo(() => filterFindingsForFile(findings, 'jailbreak.md'), [findings]);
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
              <div className="field-row">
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
              <div className="field-row">
                <label htmlFor="ov-uimori-kind">Uimori 서재 종류 (uimori_kind)</label>
                <Select
                  id="ov-uimori-kind"
                  value={doc.manifest.uimori_kind ?? ''}
                  options={[
                    { value: '', label: '자동 (기본값)' },
                    { value: 'bot', label: '봇 (bot)' },
                    { value: 'persona', label: '페르소나 (persona)' },
                    { value: 'module', label: '모듈 (module)' },
                  ]}
                  onChange={(val) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, uimori_kind: val || undefined },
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
              varReferences={varReferences}
              diagnostics={descDiags}
              focusLine={lineFor(descFile)}
              onJumpFile={onJumpFile}
            />
          </div>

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
                    diagnostics={creatorNotesDiags}
                    focusLine={lineFor('creator-notes.md')}
                    onJumpFile={onJumpFile}
                  />
                </div>
              </>
            )}
          </section>
        )}

        <section className="sheet-section">
          <h2>Uimori 확장 메타데이터</h2>

          <div className="field-row">
            <div className="field-label-row">
              <label htmlFor="ov-translation-guide">번역 가이드 (translation-guide.json)</label>
              <div className="header-cluster">
                {!showGuideJson ? (
                  <button
                    type="button"
                    className="btn-subtle btn-compact"
                    onClick={() => {
                      const initVal = { instructions: '', terms: [] };
                      setShowGuideJson(true);
                      setGuideDraft(JSON.stringify(initVal, null, 2));
                      setGuideErr(null);
                      onChange((p) => ({ ...p, translation_guide: initVal }));
                    }}
                  >
                    <Plus size={13} />
                    <span>번역 가이드 추가</span>
                  </button>
                ) : (
                  <button
                    type="button"
                    className="btn-ghost btn-compact"
                    onClick={() => {
                      setShowGuideJson(false);
                      setGuideDraft('');
                      setGuideErr(null);
                      onChange((p) => ({ ...p, translation_guide: undefined }));
                    }}
                  >
                    <Trash2 size={13} />
                    <span>제거</span>
                  </button>
                )}
              </div>
            </div>
            {showGuideJson && (
              <>
                <textarea
                  id="ov-translation-guide"
                  className="text-input mono"
                  rows={8}
                  style={{ height: 'auto', padding: '8px 10px', resize: 'vertical' }}
                  value={guideDraft}
                  onChange={(e) => {
                    const nextRaw = e.target.value;
                    setGuideDraft(nextRaw);
                    if (!nextRaw.trim()) {
                      setGuideErr(null);
                      onChange((p) => ({ ...p, translation_guide: undefined }));
                      return;
                    }
                    try {
                      const parsed = JSON.parse(nextRaw) as unknown;
                      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
                        setGuideErr('translation-guide.json은 JSON 객체여야 합니다.');
                        return;
                      }
                      setGuideErr(null);
                      onChange((p) => ({
                        ...p,
                        translation_guide: parsed as Record<string, unknown>,
                      }));
                    } catch (err) {
                      setGuideErr(err instanceof Error ? err.message : 'JSON 파싱 오류');
                    }
                  }}
                  placeholder={
                    '{\n  "instructions": "",\n  "terms": [{ "source": "", "target": "" }]\n}'
                  }
                />
                {guideErr && (
                  <span
                    className="diag-sev-error"
                    role="alert"
                    style={{ fontSize: 'var(--text-sm)' }}
                  >
                    JSON 오류: {guideErr}
                  </span>
                )}
              </>
            )}
          </div>

          {doc.kind === 'charx' && (
            <div className="field-row">
              <div className="field-label-row">
                <label htmlFor="ov-illustration-profiles">
                  삽화 프로필 (illustration-profiles.json)
                </label>
                <div className="header-cluster">
                  {!showProfilesJson ? (
                    <button
                      type="button"
                      className="btn-subtle btn-compact"
                      onClick={() => {
                        const initVal = [
                          {
                            id: 'main',
                            name: doc.manifest.name || 'Character',
                            baseAppearance: '',
                          },
                        ];
                        setShowProfilesJson(true);
                        setProfilesDraft(JSON.stringify(initVal, null, 2));
                        setProfilesErr(null);
                        onChange((p) => ({ ...p, illustration_profiles: initVal }));
                      }}
                    >
                      <Plus size={13} />
                      <span>삽화 프로필 추가</span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="btn-ghost btn-compact"
                      onClick={() => {
                        setShowProfilesJson(false);
                        setProfilesDraft('');
                        setProfilesErr(null);
                        onChange((p) => ({ ...p, illustration_profiles: undefined }));
                      }}
                    >
                      <Trash2 size={13} />
                      <span>제거</span>
                    </button>
                  )}
                </div>
              </div>
              {showProfilesJson && (
                <>
                  <textarea
                    id="ov-illustration-profiles"
                    className="text-input mono"
                    rows={8}
                    style={{ height: 'auto', padding: '8px 10px', resize: 'vertical' }}
                    value={profilesDraft}
                    onChange={(e) => {
                      const nextRaw = e.target.value;
                      setProfilesDraft(nextRaw);
                      if (!nextRaw.trim()) {
                        setProfilesErr(null);
                        onChange((p) => ({ ...p, illustration_profiles: undefined }));
                        return;
                      }
                      try {
                        const parsed = JSON.parse(nextRaw) as unknown;
                        if (!Array.isArray(parsed)) {
                          setProfilesErr('illustration-profiles.json은 JSON 배열이어야 합니다.');
                          return;
                        }
                        setProfilesErr(null);
                        onChange((p) => ({ ...p, illustration_profiles: parsed }));
                      } catch (err) {
                        setProfilesErr(err instanceof Error ? err.message : 'JSON 파싱 오류');
                      }
                    }}
                    placeholder={
                      '[\n  {\n    "id": "main",\n    "name": "Character",\n    "baseAppearance": ""\n  }\n]'
                    }
                  />
                  {profilesErr && (
                    <span
                      className="diag-sev-error"
                      role="alert"
                      style={{ fontSize: 'var(--text-sm)' }}
                    >
                      JSON 오류: {profilesErr}
                    </span>
                  )}
                </>
              )}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
