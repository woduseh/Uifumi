import { Sparkles, Wand2, X } from 'lucide-react';
import { useMemo, useState } from 'react';
import { analyzeAssetWizard, applyAssetWizard, assetUrl, optimizeAssetsWebp } from '../lib/api';
import type { AssetWizardAnalysis, WorkspaceDocument } from '../lib/types';

interface AssetsStudioProps {
  doc: WorkspaceDocument;
  onReload: () => Promise<void>;
  onNotify: (msg: string, isError?: boolean) => void;
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

export function AssetsStudio({ doc, onReload, onNotify }: AssetsStudioProps) {
  const [query, setQuery] = useState('');
  const [viewMode, setViewMode] = useState<'grid' | 'list'>('grid');
  const [busy, setBusy] = useState(false);
  const [wizard, setWizard] = useState<AssetWizardAnalysis | null>(null);
  const [wizardTarget, setWizardTarget] = useState<'global_note' | 'lorebook'>('global_note');

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return doc.assets.filter(
      (a) => !q || a.name.toLowerCase().includes(q) || a.path.toLowerCase().includes(q),
    );
  }, [doc.assets, query]);

  const handleOptimize = async () => {
    setBusy(true);
    try {
      const report = await optimizeAssetsWebp(doc.workspace_dir);
      await onReload();
      onNotify(
        `WebP 최적화 완료: ${report.converted}개 변환 (${formatBytes(report.saved_bytes)} 절감)`,
      );
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleOpenWizard = async () => {
    setBusy(true);
    try {
      const res = await analyzeAssetWizard(doc.workspace_dir);
      setWizard(res);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleApplyWizard = async () => {
    if (!wizard) return;
    setBusy(true);
    try {
      await applyAssetWizard(doc.workspace_dir, wizardTarget, wizard.generated_block);
      await onReload();
      setWizard(null);
      onNotify('에셋 출력 규칙 블록을 반영했습니다.');
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="detail-pane">
      <div className="detail-header">
        <div className="header-left">
          <h2>에셋 ({filtered.length})</h2>
          <div className="segmented" role="tablist" aria-label="에셋 보기 방식">
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewMode === 'grid'}
              onClick={() => setViewMode('grid')}
            >
              썸네일
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewMode === 'list'}
              onClick={() => setViewMode('list')}
            >
              목록
            </button>
          </div>
        </div>

        <div className="header-right">
          <input
            aria-label="에셋 검색"
            className="text-input"
            style={{ width: 180 }}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="파일명 검색"
          />
          <button type="button" className="btn-ghost" disabled={busy} onClick={handleOpenWizard}>
            <Wand2 size={15} />
            <span>출력식 마법사</span>
          </button>
          <button type="button" className="btn-subtle" disabled={busy} onClick={handleOptimize}>
            <Sparkles size={15} />
            <span>WebP 최적화</span>
          </button>
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="empty-state">
          표시할 에셋이 없습니다. 탐색기에서 공방의 assets/ 폴더에 이미지를 넣으면 자동 반영됩니다.
        </div>
      ) : viewMode === 'grid' ? (
        <div className="asset-grid">
          {filtered.map((a) => (
            <div key={a.path} className="asset-tile">
              <img
                className="asset-thumb"
                src={assetUrl(doc.workspace_dir, a.path)}
                alt={a.name}
                loading="lazy"
              />
              <div className="asset-meta">
                <span className="asset-name" title={a.path}>
                  {a.name}.{a.ext}
                </span>
                <span className="asset-size">{formatBytes(a.size_bytes)}</span>
              </div>
            </div>
          ))}
        </div>
      ) : (
        <div className="sheet-scroll">
          <div className="recent-list">
            {filtered.map((a) => (
              <div key={a.path} className="recent-row" style={{ cursor: 'default' }}>
                <div className="list-item-main">
                  <span className="recent-name">{a.name}</span>
                  <span className="recent-path">{a.path}</span>
                </div>
                <span className="recent-meta">{formatBytes(a.size_bytes)}</span>
              </div>
            ))}
          </div>
        </div>
      )}

      {wizard && (
        <div className="modal-backdrop" onClick={() => setWizard(null)}>
          <div className="modal-panel" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>에셋 출력식 마법사</h2>
              <button
                type="button"
                className="icon-mini"
                aria-label="닫기"
                onClick={() => setWizard(null)}
              >
                <X size={16} />
              </button>
            </div>
            <div className="modal-body">
              {wizard.matched_files.length === 0 ? (
                <p>assets/other/ 경로에 분석 가능한 이미지 파일이 없습니다.</p>
              ) : (
                <>
                  <p style={{ margin: 0, color: 'var(--ink-muted)' }}>
                    구분자 <strong>{wizard.delimiter || '(없음)'}</strong> 기준으로{' '}
                    {wizard.matched_files.length}개 에셋을 {wizard.segment_count}개 차원으로
                    분류했습니다.
                  </p>
                  <div className="field-row">
                    <label htmlFor="wiz-target">삽입 대상</label>
                    <select
                      id="wiz-target"
                      className="select-input"
                      value={wizardTarget}
                      onChange={(e) =>
                        setWizardTarget(e.target.value as 'global_note' | 'lorebook')
                      }
                    >
                      <option value="global_note">글로벌 노트 (global-note.md)</option>
                      <option value="lorebook">전용 상시 로어북 (에셋 출력 규칙)</option>
                    </select>
                  </div>
                  <div className="field-row">
                    <label>생성될 출력 규칙 블록</label>
                    <pre className="regex-output" style={{ maxHeight: 260, overflow: 'auto' }}>
                      {wizard.generated_block}
                    </pre>
                  </div>
                </>
              )}
            </div>
            <div className="modal-footer">
              <button type="button" className="btn-ghost" onClick={() => setWizard(null)}>
                닫기
              </button>
              {wizard.matched_files.length > 0 && (
                <button
                  type="button"
                  className="btn-primary"
                  disabled={busy}
                  onClick={handleApplyWizard}
                >
                  규칙 반영
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
