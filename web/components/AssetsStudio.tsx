import { Copy, PenSquare, Plus, Sparkles, Trash2, Upload, Wand2, X } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  analyzeAssetWizard,
  applyAssetWizard,
  assetUrl,
  deleteAsset,
  importAssetBytes,
  importAssetFiles,
  isTauriRuntime,
  optimizeAssetsWebp,
  pickAssetFiles,
  renameAsset,
  searchDanbooru,
} from '../lib/api';
import type {
  AssetEntry,
  AssetWizardAnalysis,
  DanbooruTagHit,
  WorkspaceDocument,
} from '../lib/types';

interface AssetsStudioProps {
  doc: WorkspaceDocument;
  convertWebpOnImport: boolean;
  onChangeConvertWebp: (val: boolean) => void;
  onApplyDocument: (doc: WorkspaceDocument) => void;
  onReload: () => Promise<void>;
  onNotify: (msg: string, isError?: boolean) => void;
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

async function fileToBase64(file: File): Promise<string> {
  const buf = await file.arrayBuffer();
  const bytes = new Uint8Array(buf);
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export function AssetsStudio({
  doc,
  convertWebpOnImport,
  onChangeConvertWebp,
  onApplyDocument,
  onReload,
  onNotify,
}: AssetsStudioProps) {
  const [query, setQuery] = useState('');
  const [viewMode, setViewMode] = useState<'grid' | 'list'>('grid');
  const [busy, setBusy] = useState(false);
  const [dropActive, setDropActive] = useState(false);
  const [wizard, setWizard] = useState<AssetWizardAnalysis | null>(null);
  const [wizardTarget, setWizardTarget] = useState<'global_note' | 'lorebook'>('global_note');

  const [renaming, setRenaming] = useState<AssetEntry | null>(null);
  const [renameDraft, setRenameDraft] = useState('');
  const [tagHints, setTagHints] = useState<DanbooruTagHit[]>([]);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return doc.assets.filter(
      (a) => !q || a.name.toLowerCase().includes(q) || a.path.toLowerCase().includes(q),
    );
  }, [doc.assets, query]);

  useEffect(() => {
    if (!renaming) {
      setTagHints([]);
      return;
    }
    const lastSeg =
      renameDraft
        .split(/[_\-\s]+/)
        .pop()
        ?.trim() ?? '';
    if (lastSeg.length < 2) {
      setTagHints([]);
      return;
    }
    let cancelled = false;
    void searchDanbooru(lastSeg, 6)
      .then((hits) => {
        if (!cancelled) setTagHints(hits);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [renaming, renameDraft]);

  const syncFromResponse = async (nextDoc?: WorkspaceDocument) => {
    if (nextDoc) {
      onApplyDocument(nextDoc);
    } else {
      await onReload();
    }
  };

  const handleAddFiles = async () => {
    if (isTauriRuntime()) {
      const picked = await pickAssetFiles();
      if (!picked.length) return;
      setBusy(true);
      try {
        const res = await importAssetFiles(doc.workspace_dir, picked, convertWebpOnImport);
        await syncFromResponse(res.document);
        onNotify(
          `에셋 ${res.imported.length}개 입고 완료${res.converted_webp > 0 ? ` (WebP ${res.converted_webp}개 변환, ${formatBytes(res.saved_bytes)} 절감)` : ''}`,
        );
      } catch (err) {
        onNotify(err instanceof Error ? err.message : String(err), true);
      } finally {
        setBusy(false);
      }
    } else {
      fileInputRef.current?.click();
    }
  };

  const handleUploadFileList = async (files: FileList | File[]) => {
    const arr = Array.from(files);
    if (!arr.length) return;
    setBusy(true);
    try {
      const items = await Promise.all(
        arr.map(async (f) => ({
          filename: f.name,
          data_base64: await fileToBase64(f),
        })),
      );
      const res = await importAssetBytes(doc.workspace_dir, items, convertWebpOnImport);
      await syncFromResponse(res.document);
      onNotify(
        `에셋 ${res.imported.length}개 입고 완료${res.converted_webp > 0 ? ` (WebP ${res.converted_webp}개 변환, ${formatBytes(res.saved_bytes)} 절감)` : ''}`,
      );
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleOptimize = async () => {
    setBusy(true);
    try {
      const report = await optimizeAssetsWebp(doc.workspace_dir);
      await syncFromResponse(report.document);
      const refNote =
        report.updated_files && report.updated_files.length > 0
          ? `, 본문 참조 ${report.updated_files.length}개 파일 갱신`
          : '';
      onNotify(
        `WebP 최적화 완료: ${report.converted}개 변환 (${formatBytes(report.saved_bytes)} 절감${refNote})`,
      );
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleCopyTag = async (asset: AssetEntry) => {
    const snippet = `{{raw::${asset.name}}}`;
    try {
      await navigator.clipboard.writeText(snippet);
      onNotify(`클립보드에 복사했습니다: ${snippet}`);
    } catch {
      onNotify(`복사 실패: ${snippet}`, true);
    }
  };

  const handleConfirmRename = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!renaming || !renameDraft.trim()) return;
    setBusy(true);
    try {
      const rep = await renameAsset(doc.workspace_dir, renaming.path, renameDraft.trim());
      await syncFromResponse(rep.document);
      setRenaming(null);
      const refNote =
        rep.occurrences > 0
          ? ` (참조 ${rep.occurrences}곳 / ${rep.updated_files.length}개 파일 자동 갱신)`
          : '';
      onNotify(`에셋 이름을 변경했습니다${refNote}.`);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleDelete = async (asset: AssetEntry) => {
    setBusy(true);
    try {
      const rep = await deleteAsset(doc.workspace_dir, asset.path);
      await syncFromResponse(rep.document);
      onNotify(`에셋을 삭제했습니다: ${asset.name}.${asset.ext}`);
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
      const rep = await applyAssetWizard(doc.workspace_dir, wizardTarget, wizard.generated_block);
      await syncFromResponse(rep.document);
      setWizard(null);
      onNotify('에셋 출력 규칙 블록을 반영했습니다.');
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const appendTagToRename = (tag: string) => {
    const parts = renameDraft.split('_');
    parts[parts.length - 1] = tag;
    setRenameDraft(parts.join('_'));
  };

  const allowDomDrop = !isTauriRuntime();

  return (
    <div
      className={`detail-pane${dropActive ? ' asset-drop-active' : ''}`}
      onDragOver={
        allowDomDrop
          ? (e) => {
              if (e.dataTransfer.types.includes('Files')) {
                e.preventDefault();
                setDropActive(true);
              }
            }
          : undefined
      }
      onDragLeave={allowDomDrop ? () => setDropActive(false) : undefined}
      onDrop={
        allowDomDrop
          ? (e) => {
              if (e.dataTransfer.files?.length) {
                e.preventDefault();
                setDropActive(false);
                void handleUploadFileList(e.dataTransfer.files);
              }
            }
          : undefined
      }
    >
      <input
        ref={fileInputRef}
        type="file"
        multiple
        accept="image/*,audio/*,video/*"
        style={{ display: 'none' }}
        onChange={(e) => {
          if (e.target.files?.length) {
            void handleUploadFileList(e.target.files);
            e.target.value = '';
          }
        }}
      />

      <div className="detail-header">
        <div className="header-left" style={{ flexWrap: 'wrap' }}>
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
          <label className="prop-check" style={{ paddingTop: 0 }}>
            <input
              type="checkbox"
              checked={convertWebpOnImport}
              onChange={(e) => onChangeConvertWebp(e.target.checked)}
            />
            <span>입고 시 WebP 변환</span>
          </label>
        </div>

        <div className="header-right" style={{ flexWrap: 'wrap' }}>
          <input
            aria-label="에셋 검색"
            className="text-input"
            style={{ width: 160 }}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="파일명 검색"
          />
          <button type="button" className="btn-primary" disabled={busy} onClick={handleAddFiles}>
            <Plus size={15} />
            <span>에셋 추가</span>
          </button>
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
        <div className="asset-empty-drop">
          <Upload size={24} style={{ color: 'var(--ink-muted)' }} />
          <p style={{ margin: '8px 0 4px', fontWeight: 600 }}>
            이미지 파일을 이곳에 끌어다 놓거나 [에셋 추가]를 눌러 입고하세요
          </p>
          <span style={{ color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
            PNG · JPG · WebP · GIF · 오디오/비디오 파일이 assets/other/에 바로 정리됩니다.
          </span>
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
                <div className="asset-meta-bottom">
                  <span className="asset-size">{formatBytes(a.size_bytes)}</span>
                  <div className="asset-actions">
                    <button
                      type="button"
                      className="icon-mini"
                      title={`{{raw::${a.name}}} 복사`}
                      aria-label={`${a.name} 태그 복사`}
                      onClick={() => void handleCopyTag(a)}
                    >
                      <Copy size={13} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      title="이름 변경"
                      aria-label={`${a.name} 이름 변경`}
                      onClick={() => {
                        setRenaming(a);
                        setRenameDraft(a.name);
                      }}
                    >
                      <PenSquare size={13} />
                    </button>
                    <button
                      type="button"
                      className="icon-mini"
                      title="에셋 삭제"
                      aria-label={`${a.name} 삭제`}
                      onClick={() => void handleDelete(a)}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                </div>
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
                  <span className="recent-name">
                    {a.name}.{a.ext}
                  </span>
                  <span className="recent-path">{a.path}</span>
                </div>
                <div className="recent-right">
                  <span className="recent-meta">{formatBytes(a.size_bytes)}</span>
                  <button
                    type="button"
                    className="icon-mini"
                    title={`{{raw::${a.name}}} 복사`}
                    aria-label={`${a.name} 태그 복사`}
                    onClick={() => void handleCopyTag(a)}
                  >
                    <Copy size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini"
                    title="이름 변경"
                    aria-label={`${a.name} 이름 변경`}
                    onClick={() => {
                      setRenaming(a);
                      setRenameDraft(a.name);
                    }}
                  >
                    <PenSquare size={14} />
                  </button>
                  <button
                    type="button"
                    className="icon-mini"
                    title="삭제"
                    aria-label={`${a.name} 삭제`}
                    onClick={() => void handleDelete(a)}
                  >
                    <Trash2 size={14} />
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {renaming && (
        <div className="modal-backdrop" onClick={() => setRenaming(null)}>
          <div className="modal-panel" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2>에셋 이름 변경</h2>
              <button
                type="button"
                className="icon-mini"
                aria-label="닫기"
                onClick={() => setRenaming(null)}
              >
                <X size={16} />
              </button>
            </div>
            <form onSubmit={handleConfirmRename}>
              <div className="modal-body">
                <div className="field-row">
                  <label htmlFor="asset-rename-input">새 이름 (확장자 .{renaming.ext} 유지)</label>
                  <input
                    id="asset-rename-input"
                    className="text-input mono"
                    value={renameDraft}
                    onChange={(e) => setRenameDraft(e.target.value)}
                  />
                </div>
                {tagHints.length > 0 && (
                  <div className="field-row">
                    <label>Danbooru 태그 추천 (클릭해 적용)</label>
                    <div className="danbooru-chips">
                      {tagHints.map((h) => (
                        <button
                          key={h.tag}
                          type="button"
                          className="var-jump-btn"
                          onClick={() => appendTagToRename(h.tag)}
                        >
                          {h.tag}
                        </button>
                      ))}
                    </div>
                  </div>
                )}
              </div>
              <div className="modal-footer">
                <button type="button" className="btn-ghost" onClick={() => setRenaming(null)}>
                  취소
                </button>
                <button
                  type="submit"
                  className="btn-primary"
                  disabled={busy || !renameDraft.trim()}
                >
                  이름 변경
                </button>
              </div>
            </form>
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
