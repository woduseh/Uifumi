import { useMemo } from 'react';
import { filterFindingsForFile } from '../lib/cm-diagnostics';
import type { DiagnosticFinding, FocusRequest, VarLocation, WorkspaceDocument } from '../lib/types';
import { CodeEditor } from './CodeEditor';
import { DraftListInput } from './DraftListInput';

interface OverviewEditorProps {
  doc: WorkspaceDocument;
  focusRequest?: FocusRequest | null;
  findings?: DiagnosticFinding[];
  onChange: (updater: (prev: WorkspaceDocument) => WorkspaceDocument) => void;
  varReferences?: Record<string, VarLocation[]>;
  onJumpFile: (file: string, line?: number) => void;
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

  const descDiags = useMemo(() => filterFindingsForFile(findings, descFile), [findings, descFile]);
  const globalNoteDiags = useMemo(
    () => filterFindingsForFile(findings, 'global-note.md'),
    [findings],
  );
  const creatorNotesDiags = useMemo(
    () => filterFindingsForFile(findings, 'creator-notes.md'),
    [findings],
  );

  const lineFor = (file: string) =>
    focusRequest?.file === file && focusRequest.line
      ? { line: focusRequest.line, nonce: focusRequest.nonce }
      : null;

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
            </div>
          ) : (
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
                  value={doc.manifest.temperature ?? 80}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, temperature: Number(e.target.value) },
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
                  value={doc.manifest.max_context ?? 4000}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, max_context: Number(e.target.value) },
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
                  value={doc.manifest.max_response ?? 1000}
                  onChange={(e) =>
                    onChange((p) => ({
                      ...p,
                      manifest: { ...p.manifest, max_response: Number(e.target.value) },
                    }))
                  }
                />
              </div>
            </div>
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

        {doc.kind === 'charx' && (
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
                placeholderText="key=value 형식으로 한 줄에 하나씩 입력합니다."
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
          </section>
        )}
      </div>
    </div>
  );
}
