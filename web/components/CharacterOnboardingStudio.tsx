import { ArrowDown, ArrowUp, Plus, Trash2 } from 'lucide-react';
import { useMemo } from 'react';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import { reorderList } from '../lib/reorder';
import type {
  CharacterOnboarding,
  DiagnosticFinding,
  FocusRequest,
  OnboardingOption,
  OnboardingQuestion,
  VarLocation,
  WorkspaceDocument,
} from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { Select } from './Select';

const MODE_OPTIONS = [
  { value: 'form', label: '질문 폼 (form)' },
  { value: 'html', label: '커스텀 HTML (html)' },
] as const;

const QUESTION_TYPE_OPTIONS = [
  { value: 'single', label: '단일 선택 (single)' },
  { value: 'multiple', label: '복수 선택 (multiple)' },
  { value: 'text', label: '자유 입력 (text)' },
] as const;

interface CharacterOnboardingStudioProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
  onNotifyUndo?: (text: string, onUndo: () => void) => void;
}

function createEmptyOnboarding(): CharacterOnboarding {
  return {
    enabled: true,
    mode: 'form',
    title: '',
    description: '',
    questions: [],
    html: '',
    full_custom_html: false,
    floating_button: false,
    floating_button_html: '',
  };
}

function nextQuestionId(questions: OnboardingQuestion[]): string {
  const used = new Set(questions.map((q) => q.id));
  let n = questions.length + 1;
  while (used.has(`q_${n}`)) {
    n += 1;
  }
  return `q_${n}`;
}

export function CharacterOnboardingStudio({
  doc,
  focusRequest,
  findings,
  onChange,
  varReferences,
  onJumpFile,
  onNotifyUndo,
}: CharacterOnboardingStudioProps) {
  const onboarding = doc.onboarding ?? null;

  const configDiags = useMemo(
    () => filterFindingsForFile(findings, 'onboarding/config.yaml'),
    [findings],
  );
  const indexHtmlDiags = useMemo(
    () => filterFindingsForFile(findings, 'onboarding/index.html'),
    [findings],
  );
  const fabHtmlDiags = useMemo(
    () => filterFindingsForFile(findings, 'onboarding/floating-button.html'),
    [findings],
  );

  const lineFor = (file: string) =>
    focusRequest?.file === file && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

  const updateOnboarding = (updater: (ob: CharacterOnboarding) => CharacterOnboarding) => {
    onChange((prev) => ({
      ...prev,
      onboarding: updater(prev.onboarding ?? createEmptyOnboarding()),
    }));
  };

  const handleCreateOnboarding = () => {
    onChange((prev) => ({
      ...prev,
      onboarding: createEmptyOnboarding(),
    }));
  };

  const handleRemoveOnboarding = () => {
    const snapshot = doc.onboarding ?? null;
    onChange((prev) => ({
      ...prev,
      onboarding: undefined,
    }));
    if (snapshot && onNotifyUndo) {
      onNotifyUndo('캐릭터 온보딩 설정을 제거했습니다.', () => {
        onChange((prev) => ({ ...prev, onboarding: snapshot }));
      });
    }
  };

  if (!onboarding) {
    return (
      <div className="sheet-scroll">
        <div className="sheet-inner">
          <section className="sheet-section">
            <h2>캐릭터 온보딩</h2>
            <div className="onboarding-empty-card">
              <p className="onboarding-empty-title">아직 온보딩이 설정되지 않은 캐릭터입니다.</p>
              <p className="onboarding-empty-desc">
                온보딩을 추가하면 첫 대화 시작 전 질문 폼(<code>form</code>) 또는 커스텀 HTML(
                <code>html</code>)로 초기 채팅 변수를 설정할 수 있습니다. 온보딩을 사용하지 않는
                카드는 <code>onboarding/</code> 파일을 생성하지 않습니다.
              </p>
              <div>
                <button type="button" className="btn-primary" onClick={handleCreateOnboarding}>
                  <Plus size={15} />
                  <span>캐릭터 온보딩 만들기</span>
                </button>
              </div>
            </div>
          </section>
        </div>
      </div>
    );
  }

  const modeOptions = MODE_OPTIONS.some((o) => o.value === onboarding.mode)
    ? MODE_OPTIONS
    : [...MODE_OPTIONS, { value: onboarding.mode, label: `${onboarding.mode} (사용자 정의)` }];

  const extraKeys = onboarding.extra ? Object.keys(onboarding.extra) : [];

  const updateQuestion = (idx: number, updater: (q: OnboardingQuestion) => OnboardingQuestion) => {
    updateOnboarding((ob) => ({
      ...ob,
      questions: ob.questions.map((q, i) => (i === idx ? updater(q) : q)),
    }));
  };

  const handleAddQuestion = () => {
    updateOnboarding((ob) => ({
      ...ob,
      questions: [
        ...ob.questions,
        {
          id: nextQuestionId(ob.questions),
          title: '',
          description: '',
          type: 'single',
          var_name: '',
          required: false,
          placeholder: '',
          options: [{ label: '옵션 1', value: 'option_1' }],
        },
      ],
    }));
  };

  const handleRemoveQuestion = (idx: number) => {
    const removed = onboarding.questions[idx];
    updateOnboarding((ob) => ({
      ...ob,
      questions: ob.questions.filter((_, i) => i !== idx),
    }));
    if (removed && onNotifyUndo) {
      onNotifyUndo(
        `온보딩 질문 '${removed.title || removed.id || idx + 1}'을(를) 삭제했습니다.`,
        () => {
          updateOnboarding((ob) => {
            const next = [...ob.questions];
            next.splice(Math.min(idx, next.length), 0, removed);
            return { ...ob, questions: next };
          });
        },
      );
    }
  };

  const handleMoveQuestion = (from: number, to: number) => {
    updateOnboarding((ob) => ({
      ...ob,
      questions: reorderList(ob.questions, from, to, from < to ? 'after' : 'before').next,
    }));
  };

  const updateOption = (
    qIdx: number,
    optIdx: number,
    updater: (o: OnboardingOption) => OnboardingOption,
  ) => {
    updateQuestion(qIdx, (q) => ({
      ...q,
      options: (q.options ?? []).map((o, i) => (i === optIdx ? updater(o) : o)),
    }));
  };

  return (
    <div className="sheet-scroll">
      <div className="sheet-inner">
        <section className="sheet-section">
          <div className="onboarding-section-head">
            <div className="onboarding-section-head-title">
              <h2>캐릭터 온보딩</h2>
              <span className="field-filename">onboarding/config.yaml</span>
            </div>
            <button
              type="button"
              className="btn-subtle btn-compact"
              onClick={handleRemoveOnboarding}
            >
              <Trash2 size={14} />
              <span>온보딩 제거</span>
            </button>
          </div>

          {configDiags.length > 0 && (
            <div className="onboarding-diag-list" role="alert">
              {configDiags.map((d, idx) => (
                <div
                  key={`${d.code}-${d.line ?? 0}-${idx}`}
                  className={`onboarding-diag-item severity-${d.severity}`}
                >
                  <span className="mono onboarding-diag-code">{d.code}</span>
                  <span>{d.message}</span>
                </div>
              ))}
            </div>
          )}

          <div className="props-switches">
            <label className="prop-check">
              <input
                type="checkbox"
                checked={onboarding.enabled}
                onChange={(e) => updateOnboarding((ob) => ({ ...ob, enabled: e.target.checked }))}
              />
              <span>온보딩 활성화 (enabled)</span>
            </label>
            <label className="prop-check">
              <input
                type="checkbox"
                checked={onboarding.floating_button}
                onChange={(e) =>
                  updateOnboarding((ob) => ({ ...ob, floating_button: e.target.checked }))
                }
              />
              <span>플로팅 버튼 표시 (floating_button)</span>
            </label>
            <label className="prop-check">
              <input
                type="checkbox"
                checked={onboarding.full_custom_html}
                onChange={(e) =>
                  updateOnboarding((ob) => ({ ...ob, full_custom_html: e.target.checked }))
                }
              />
              <span>전체 커스텀 HTML (full_custom_html)</span>
            </label>
          </div>

          <div className="form-grid-2">
            <div className="field-row">
              <label htmlFor="ob-mode">표시 모드 (mode)</label>
              <Select
                id="ob-mode"
                ariaLabel="온보딩 표시 모드"
                value={onboarding.mode}
                options={modeOptions}
                onChange={(mode) => updateOnboarding((ob) => ({ ...ob, mode }))}
              />
            </div>
            <div className="field-row">
              <label htmlFor="ob-title">제목 (title)</label>
              <input
                id="ob-title"
                className="text-input"
                value={onboarding.title}
                placeholder="온보딩 화면 제목"
                onChange={(e) => updateOnboarding((ob) => ({ ...ob, title: e.target.value }))}
              />
            </div>
            <div className="field-row" style={{ gridColumn: '1 / -1' }}>
              <label htmlFor="ob-description">설명 (description)</label>
              <textarea
                id="ob-description"
                className="text-input onboarding-textarea"
                rows={2}
                value={onboarding.description}
                placeholder="사용자에게 보여줄 안내 문구"
                onChange={(e) => updateOnboarding((ob) => ({ ...ob, description: e.target.value }))}
              />
            </div>
          </div>

          {extraKeys.length > 0 && (
            <p className="onboarding-extra-note">
              미인식 확장 필드 {extraKeys.length}개 무손실 보존 중:{' '}
              <span className="mono">{extraKeys.join(', ')}</span>
            </p>
          )}
        </section>

        <section className="sheet-section">
          <div className="onboarding-section-head">
            <div className="onboarding-section-head-title">
              <h2>질문 목록 ({onboarding.questions.length})</h2>
              <span className="field-filename">onboarding/config.yaml</span>
            </div>
            <button type="button" className="btn-subtle btn-compact" onClick={handleAddQuestion}>
              <Plus size={14} />
              <span>질문 추가</span>
            </button>
          </div>

          {onboarding.questions.length === 0 ? (
            <div className="empty-state" style={{ padding: 18 }}>
              등록된 질문이 없습니다. <code>form</code> 모드에서 사용할 질문을 추가하거나 아래
              커스텀 HTML을 편집하세요.
            </div>
          ) : (
            <div className="onboarding-question-list">
              {onboarding.questions.map((q, qIdx) => {
                const qTypeOptions = QUESTION_TYPE_OPTIONS.some((o) => o.value === q.type)
                  ? QUESTION_TYPE_OPTIONS
                  : [...QUESTION_TYPE_OPTIONS, { value: q.type, label: `${q.type} (사용자 정의)` }];
                const options = q.options ?? [];
                const showOptions = q.type !== 'text' || options.length > 0;
                return (
                  <div key={`ob-q-${q.id || 'item'}-${qIdx}`} className="onboarding-question-card">
                    <div className="onboarding-question-head">
                      <span className="onboarding-question-index">
                        질문 {qIdx + 1}
                        {q.title ? ` · ${q.title}` : ''}
                      </span>
                      <div className="header-cluster">
                        <button
                          type="button"
                          className="icon-mini"
                          aria-label="질문 위로 이동"
                          disabled={qIdx === 0}
                          onClick={() => handleMoveQuestion(qIdx, qIdx - 1)}
                        >
                          <ArrowUp size={13} />
                        </button>
                        <button
                          type="button"
                          className="icon-mini"
                          aria-label="질문 아래로 이동"
                          disabled={qIdx === onboarding.questions.length - 1}
                          onClick={() => handleMoveQuestion(qIdx, qIdx + 1)}
                        >
                          <ArrowDown size={13} />
                        </button>
                        <button
                          type="button"
                          className="icon-mini"
                          aria-label="질문 삭제"
                          onClick={() => handleRemoveQuestion(qIdx)}
                        >
                          <Trash2 size={13} />
                        </button>
                      </div>
                    </div>

                    <div className="form-grid-2">
                      <div className="field-row">
                        <label htmlFor={`ob-q-title-${qIdx}`}>질문 제목 (title)</label>
                        <input
                          id={`ob-q-title-${qIdx}`}
                          className="text-input"
                          value={q.title}
                          placeholder="예: 시작 직업을 선택하세요"
                          onChange={(e) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, title: e.target.value }))
                          }
                        />
                      </div>
                      <div className="field-row">
                        <label htmlFor={`ob-q-var-${qIdx}`}>채팅 변수명 (var_name)</label>
                        <input
                          id={`ob-q-var-${qIdx}`}
                          className="text-input mono"
                          value={q.var_name}
                          placeholder="예: hero_class"
                          onChange={(e) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, var_name: e.target.value }))
                          }
                        />
                      </div>
                      <div className="field-row">
                        <label htmlFor={`ob-q-type-${qIdx}`}>질문 유형 (type)</label>
                        <Select
                          id={`ob-q-type-${qIdx}`}
                          ariaLabel={`질문 ${qIdx + 1} 유형`}
                          value={q.type}
                          options={qTypeOptions}
                          onChange={(nextType) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, type: nextType }))
                          }
                        />
                      </div>
                      <div className="field-row">
                        <label htmlFor={`ob-q-id-${qIdx}`}>질문 ID (id)</label>
                        <input
                          id={`ob-q-id-${qIdx}`}
                          className="text-input mono"
                          value={q.id}
                          placeholder={`q_${qIdx + 1}`}
                          onChange={(e) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, id: e.target.value }))
                          }
                        />
                      </div>
                      <div className="field-row">
                        <label htmlFor={`ob-q-desc-${qIdx}`}>부가 설명 (선택)</label>
                        <input
                          id={`ob-q-desc-${qIdx}`}
                          className="text-input"
                          value={q.description ?? ''}
                          placeholder="질문 아래에 표시될 안내"
                          onChange={(e) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, description: e.target.value }))
                          }
                        />
                      </div>
                      <div className="field-row">
                        <label htmlFor={`ob-q-ph-${qIdx}`}>입력 힌트 (placeholder)</label>
                        <input
                          id={`ob-q-ph-${qIdx}`}
                          className="text-input"
                          value={q.placeholder ?? ''}
                          placeholder="자유 입력 안내 문구"
                          onChange={(e) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, placeholder: e.target.value }))
                          }
                        />
                      </div>
                    </div>

                    <div className="props-switches">
                      <label className="prop-check">
                        <input
                          type="checkbox"
                          checked={Boolean(q.required)}
                          onChange={(e) =>
                            updateQuestion(qIdx, (cur) => ({ ...cur, required: e.target.checked }))
                          }
                        />
                        <span>필수 입력 (required)</span>
                      </label>
                    </div>

                    {showOptions && (
                      <div className="onboarding-options-block">
                        <div className="field-label-row">
                          <span className="onboarding-options-label">
                            선택지 ({options.length})
                          </span>
                          <button
                            type="button"
                            className="btn-subtle btn-compact"
                            onClick={() =>
                              updateQuestion(qIdx, (cur) => {
                                const list = cur.options ?? [];
                                const idx = list.length + 1;
                                return {
                                  ...cur,
                                  options: [
                                    ...list,
                                    { label: `옵션 ${idx}`, value: `option_${idx}` },
                                  ],
                                };
                              })
                            }
                          >
                            <Plus size={13} />
                            <span>선택지 추가</span>
                          </button>
                        </div>

                        {options.length > 0 && (
                          <div className="onboarding-option-list">
                            {options.map((opt, optIdx) => (
                              <div
                                key={`ob-opt-${qIdx}-${optIdx}`}
                                className="onboarding-option-row"
                              >
                                <input
                                  aria-label={`질문 ${qIdx + 1} 선택지 ${optIdx + 1} 표시 이름`}
                                  className="text-input"
                                  value={opt.label}
                                  placeholder="표시 이름 (label)"
                                  onChange={(e) =>
                                    updateOption(qIdx, optIdx, (cur) => ({
                                      ...cur,
                                      label: e.target.value,
                                    }))
                                  }
                                />
                                <input
                                  aria-label={`질문 ${qIdx + 1} 선택지 ${optIdx + 1} 저장값`}
                                  className="text-input mono"
                                  value={opt.value}
                                  placeholder="변수 저장값 (value)"
                                  onChange={(e) =>
                                    updateOption(qIdx, optIdx, (cur) => ({
                                      ...cur,
                                      value: e.target.value,
                                    }))
                                  }
                                />
                                <button
                                  type="button"
                                  className="icon-mini"
                                  aria-label="선택지 위로 이동"
                                  disabled={optIdx === 0}
                                  onClick={() =>
                                    updateQuestion(qIdx, (cur) => ({
                                      ...cur,
                                      options: reorderList(
                                        cur.options ?? [],
                                        optIdx,
                                        optIdx - 1,
                                        'before',
                                      ).next,
                                    }))
                                  }
                                >
                                  <ArrowUp size={13} />
                                </button>
                                <button
                                  type="button"
                                  className="icon-mini"
                                  aria-label="선택지 아래로 이동"
                                  disabled={optIdx === options.length - 1}
                                  onClick={() =>
                                    updateQuestion(qIdx, (cur) => ({
                                      ...cur,
                                      options: reorderList(
                                        cur.options ?? [],
                                        optIdx,
                                        optIdx + 1,
                                        'after',
                                      ).next,
                                    }))
                                  }
                                >
                                  <ArrowDown size={13} />
                                </button>
                                <button
                                  type="button"
                                  className="icon-mini"
                                  aria-label="선택지 삭제"
                                  onClick={() =>
                                    updateQuestion(qIdx, (cur) => ({
                                      ...cur,
                                      options: (cur.options ?? []).filter((_, i) => i !== optIdx),
                                    }))
                                  }
                                >
                                  <Trash2 size={13} />
                                </button>
                              </div>
                            ))}
                          </div>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>

        <section className="sheet-section">
          <div className="field-row">
            <div className="field-label-row">
              <label>온보딩 HTML</label>
              <span className="field-filename">onboarding/index.html</span>
            </div>
            <p className="onboarding-helper-hint">
              <code>risu-change-var-name</code>, <code>risu-change-var-value</code>,{' '}
              <code>risu-change-var-mode</code>(<code>set</code>/<code>toggle</code>),{' '}
              <code>risu-onboarding-action</code>(<code>done</code>/<code>skip</code>/
              <code>close</code>) 속성과 실시간 CBS·에셋 참조를 지원합니다.{' '}
              <code>full_custom_html</code> 모드에서는 RisuAI 호환을 위해 완료·닫기 액션을 직접
              배치하세요(Uimori에서는 미포함 시 폴백 액션 바가 표시됩니다). 인라인 <code>on*</code>{' '}
              이벤트와 <code>&lt;script&gt;</code>는 DOMPurify에서 제거되며, 비워 두면 파일을
              생성하지 않습니다.
            </p>
            <CodeEditor
              docKey={`${doc.workspace_dir}:onboarding-html`}
              value={onboarding.html}
              onChange={(html) => updateOnboarding((ob) => ({ ...ob, html }))}
              language="html"
              bordered
              filePath="onboarding/index.html"
              varReferences={varReferences}
              diagnostics={indexHtmlDiags}
              focusLine={lineFor('onboarding/index.html')}
              onJumpFile={onJumpFile}
              placeholderText="커스텀 HTML 모드에서 렌더링할 온보딩 HTML을 입력합니다."
            />
          </div>

          <div className="field-row">
            <div className="field-label-row">
              <label>플로팅 버튼 HTML (선택)</label>
              <span className="field-filename">onboarding/floating-button.html</span>
            </div>
            <CodeEditor
              docKey={`${doc.workspace_dir}:onboarding-fab-html`}
              value={onboarding.floating_button_html}
              onChange={(floating_button_html) =>
                updateOnboarding((ob) => ({ ...ob, floating_button_html }))
              }
              language="html"
              bordered
              filePath="onboarding/floating-button.html"
              varReferences={varReferences}
              diagnostics={fabHtmlDiags}
              focusLine={lineFor('onboarding/floating-button.html')}
              onJumpFile={onJumpFile}
              placeholderText="플로팅 버튼 커스텀 HTML을 입력합니다. 비워 두면 기본 버튼이 사용되며 파일을 생성하지 않습니다."
            />
          </div>
        </section>
      </div>
    </div>
  );
}
