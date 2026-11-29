import { GitCompare, X } from 'lucide-react';
import { useState } from 'react';
import { diffTargets, isTauriRuntime, pickPath } from '../lib/api';
import type { DiffReport } from '../lib/types';

interface DiffModalProps {
  defaultLeftPath: string;
  onClose: () => void;
}

export function DiffModal({ defaultLeftPath, onClose }: DiffModalProps) {
  const [leftPath, setLeftPath] = useState(defaultLeftPath);
  const [rightPath, setRightPath] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [report, setReport] = useState<DiffReport | null>(null);
  const [selectedPath, setSelectedPath] = useState<string | null>(null);
  const native = isTauriRuntime();

  const runDiff = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!leftPath.trim() || !rightPath.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const res = await diffTargets(leftPath.trim(), rightPath.trim());
      setReport(res);
      setSelectedPath(res.files[0]?.path ?? null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const activeFile = report?.files.find((f) => f.path === selectedPath) ?? report?.files[0] ?? null;

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-panel modal-wide" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <div className="header-left">
            <GitCompare size={17} />
            <h2>아카이브 · 공방 비교 (Diff)</h2>
          </div>
          <button type="button" className="icon-mini" aria-label="닫기" onClick={onClose}>
            <X size={16} />
          </button>
        </div>

        <form onSubmit={runDiff} className="modal-body">
          <div className="form-grid-2">
            <div className="field-row">
              <label htmlFor="diff-left">기준 대상 (A: 폴더 또는 아카이브)</label>
              <div className="field-inline">
                <input
                  id="diff-left"
                  className="text-input mono"
                  value={leftPath}
                  onChange={(e) => setLeftPath(e.target.value)}
                  placeholder="예: D:\Projects\my-bot 또는 v1.charx"
                />
                {native && (
                  <button
                    type="button"
                    className="btn-subtle"
                    onClick={async () => {
                      const picked = await pickPath({ directory: false });
                      if (picked) setLeftPath(picked);
                    }}
                  >
                    파일
                  </button>
                )}
              </div>
            </div>

            <div className="field-row">
              <label htmlFor="diff-right">비교 대상 (B: 폴더 또는 아카이브)</label>
              <div className="field-inline">
                <input
                  id="diff-right"
                  className="text-input mono"
                  value={rightPath}
                  onChange={(e) => setRightPath(e.target.value)}
                  placeholder="예: D:\Projects\v2.charx"
                />
                {native && (
                  <>
                    <button
                      type="button"
                      className="btn-subtle"
                      onClick={async () => {
                        const picked = await pickPath({ directory: false });
                        if (picked) setRightPath(picked);
                      }}
                    >
                      파일
                    </button>
                    <button
                      type="button"
                      className="btn-subtle"
                      onClick={async () => {
                        const picked = await pickPath({ directory: true });
                        if (picked) setRightPath(picked);
                      }}
                    >
                      폴더
                    </button>
                  </>
                )}
              </div>
            </div>
          </div>

          <div className="form-actions">
            {error && (
              <span
                style={{ marginRight: 'auto', color: 'var(--danger)', fontSize: 'var(--text-sm)' }}
              >
                {error}
              </span>
            )}
            <button
              type="submit"
              className="btn-primary"
              disabled={busy || !leftPath.trim() || !rightPath.trim()}
            >
              <GitCompare size={14} />
              <span>{busy ? '비교 중...' : '비교 실행'}</span>
            </button>
          </div>

          {report && (
            <div className="diff-result-shell">
              <div className="diff-summary-bar">
                <span>
                  추가 <strong style={{ color: 'var(--ok)' }}>{report.added_count}</strong>
                </span>
                <span>
                  수정 <strong style={{ color: 'var(--warning)' }}>{report.modified_count}</strong>
                </span>
                <span>
                  삭제 <strong style={{ color: 'var(--danger)' }}>{report.removed_count}</strong>
                </span>
                <span style={{ color: 'var(--ink-muted)' }}>
                  변경 없음 {report.unchanged_count}
                </span>
              </div>

              {report.files.length === 0 ? (
                <div className="empty-state">두 대상의 내용과 에셋이 완전히 동일합니다.</div>
              ) : (
                <div className="diff-split">
                  <div className="diff-file-list">
                    {report.files.map((f) => (
                      <button
                        key={f.path}
                        type="button"
                        className={`list-item${activeFile?.path === f.path ? ' selected' : ''}`}
                        onClick={() => setSelectedPath(f.path)}
                      >
                        <div className="list-item-main">
                          <span className="list-item-title">{f.path}</span>
                          <span className="list-item-sub">
                            {f.kind === 'asset' ? '에셋' : '텍스트'} ·{' '}
                            {f.size_delta >= 0 ? '+' : ''}
                            {f.size_delta} B
                          </span>
                        </div>
                        <span className={`diff-badge ${f.status}`}>
                          {f.status === 'added' ? 'A' : f.status === 'removed' ? 'D' : 'M'}
                        </span>
                      </button>
                    ))}
                  </div>

                  <div className="diff-code-pane">
                    {activeFile?.kind === 'asset' ? (
                      <div className="empty-state">
                        바이너리 에셋 파일 ({activeFile.path}) —{' '}
                        {activeFile.status === 'added'
                          ? '새로 추가됨'
                          : activeFile.status === 'removed'
                            ? '삭제됨'
                            : '해시 변경됨'}
                      </div>
                    ) : (
                      <pre className="diff-pre">
                        {(activeFile?.unified_diff || '(표시할 텍스트 diff 없음)')
                          .split('\n')
                          .map((line, i) => {
                            const cls = line.startsWith('+')
                              ? 'diff-line add'
                              : line.startsWith('-')
                                ? 'diff-line del'
                                : line.startsWith('@@')
                                  ? 'diff-line hunk'
                                  : 'diff-line';
                            return (
                              <div key={i} className={cls}>
                                {line}
                              </div>
                            );
                          })}
                      </pre>
                    )}
                  </div>
                </div>
              )}
            </div>
          )}
        </form>
      </div>
    </div>
  );
}
