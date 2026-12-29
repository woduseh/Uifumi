import {
  CheckSquare,
  Copy,
  Eye,
  Film,
  Music,
  PenSquare,
  Plus,
  Search,
  Sparkles,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import {
  deleteAsset,
  deleteAssetsBatch,
  importAssetBytes,
  importAssetFiles,
  isTauriRuntime,
  optimizeAssetsWebp,
  pickAssetFiles,
  renameAsset,
  thumbUrl,
} from '../lib/api';
import type { AssetEntry, WorkspaceDocument } from '../lib/types';
import {
  AssetBatchDeleteModal,
  AssetDeleteModal,
  AssetPreviewModal,
  AssetRenameModal,
} from './AssetModals';
import { Select } from './Select';

interface AssetsStudioProps {
  doc: WorkspaceDocument;
  convertWebpOnImport: boolean;
  webpLossless: boolean;
  importSubdir?: string;
  onChangeConvertWebp: (val: boolean) => void;
  onChangeWebpLossless: (val: boolean) => void;
  onChangeImportSubdir?: (val: string) => void;
  onFlushSave: () => Promise<boolean>;
  onSyncDocument: (nextDoc?: WorkspaceDocument) => Promise<void>;
  onNotify: (msg: string, isError?: boolean) => void;
}

const GRID_PADDING = 20;
const GRID_GAP = 14;
const MIN_TILE_WIDTH = 172;
const TILE_META_HEIGHT = 68;
const LIST_ROW_STEP = 66;
const AUDIO_EXTS = new Set(['mp3', 'ogg', 'wav', 'flac', 'm4a', 'aac']);
const VIDEO_EXTS = new Set(['mp4', 'webm', 'mov', 'mkv']);
const STANDARD_SUBDIRS = ['other', 'icon', 'background'] as const;

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

function extractSubdir(relPath: string): string {
  const norm = relPath.replace(/\\/g, '/').replace(/^assets\//, '');
  const idx = norm.lastIndexOf('/');
  return idx > 0 ? norm.slice(0, idx) : 'other';
}

async function fileToBase64(file: File): Promise<string> {
  const buf = await file.arrayBuffer();
  const bytes = new Uint8Array(buf);
  const chunks: string[] = [];
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    chunks.push(String.fromCharCode(...bytes.subarray(i, i + chunk)));
  }
  return btoa(chunks.join(''));
}

export function AssetsStudio({
  doc,
  convertWebpOnImport,
  webpLossless,
  importSubdir = 'other',
  onChangeConvertWebp,
  onChangeWebpLossless,
  onChangeImportSubdir,
  onFlushSave,
  onSyncDocument,
  onNotify,
}: AssetsStudioProps) {
  const [query, setQuery] = useState('');
  const [subdirFilter, setSubdirFilter] = useState('all');
  const [localSubdir, setLocalSubdir] = useState(importSubdir);
  const [viewMode, setViewMode] = useState<'grid' | 'list'>('grid');
  const [busy, setBusy] = useState(false);
  const [dropActive, setDropActive] = useState(false);
  const [previewing, setPreviewing] = useState<AssetEntry | null>(null);
  const [renaming, setRenaming] = useState<AssetEntry | null>(null);
  const [deleting, setDeleting] = useState<AssetEntry | null>(null);
  const [selectedPaths, setSelectedPaths] = useState<string[]>([]);
  const [batchDeleting, setBatchDeleting] = useState(false);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState({ width: 960, height: 640 });
  const [scrollEl, setScrollEl] = useState<HTMLDivElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const activeSubdir = onChangeImportSubdir ? importSubdir : localSubdir;
  const setActiveSubdir = onChangeImportSubdir ?? setLocalSubdir;

  const existingSubdirs = useMemo(() => {
    const set = new Set<string>();
    for (const a of doc.assets) {
      set.add(extractSubdir(a.path));
    }
    return [...set].sort();
  }, [doc.assets]);

  const importSubdirOptions = useMemo(() => {
    const set = new Set<string>(STANDARD_SUBDIRS);
    for (const s of existingSubdirs) set.add(s);
    if (activeSubdir) set.add(activeSubdir);
    return [...set].map((s) => ({ value: s, label: `assets/${s}/` }));
  }, [existingSubdirs, activeSubdir]);

  const filterSubdirOptions = useMemo(
    () => [
      { value: 'all', label: '폴더: 전체' },
      ...existingSubdirs.map((s) => ({ value: s, label: `assets/${s}/` })),
    ],
    [existingSubdirs],
  );

  const effectiveSubdirFilter =
    subdirFilter === 'all' || existingSubdirs.includes(subdirFilter) ? subdirFilter : 'all';

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return doc.assets.filter((a) => {
      if (effectiveSubdirFilter !== 'all' && extractSubdir(a.path) !== effectiveSubdirFilter) {
        return false;
      }
      if (!q) return true;
      return (
        a.name.toLowerCase().includes(q) ||
        a.path.toLowerCase().includes(q) ||
        (a.aliases ?? []).some((al) => al.toLowerCase().includes(q))
      );
    });
  }, [doc.assets, query, effectiveSubdirFilter]);

  const selectedSet = useMemo(() => new Set(selectedPaths), [selectedPaths]);

  const selectedAssets = useMemo(
    () => doc.assets.filter((a) => selectedSet.has(a.path)),
    [doc.assets, selectedSet],
  );

  // Drop stale selections whenever assets change or workspace switches.
  useEffect(() => {
    const existing = new Set(doc.assets.map((a) => a.path));
    setSelectedPaths((prev) => {
      const next = prev.filter((p) => existing.has(p));
      return next.length === prev.length ? prev : next;
    });
  }, [doc.assets]);

  useEffect(() => {
    if (!scrollEl) return;
    const sync = () => {
      const nextW = scrollEl.clientWidth || 960;
      const nextH = scrollEl.clientHeight || 640;
      setViewport((prev) =>
        prev.width === nextW && prev.height === nextH ? prev : { width: nextW, height: nextH },
      );
    };
    sync();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(sync);
    ro.observe(scrollEl);
    return () => ro.disconnect();
  }, [scrollEl]);

  const resetScroll = () => {
    setScrollTop(0);
    if (scrollEl) {
      scrollEl.scrollTop = 0;
    }
  };

  const toggleSelectPath = (path: string) => {
    setSelectedPaths((prev) =>
      prev.includes(path) ? prev.filter((p) => p !== path) : [...prev, path],
    );
  };

  const selectAllFiltered = () => {
    setSelectedPaths((prev) => {
      const next = new Set(prev);
      for (const a of filtered) next.add(a.path);
      return [...next];
    });
  };

  const ensureSavedBeforeAssetMutation = async (): Promise<boolean> => {
    const saved = await onFlushSave();
    if (!saved) {
      onNotify('미저장 변경 또는 외부 편집 충돌을 먼저 해결한 뒤 에셋 작업을 실행해 주세요.', true);
    }
    return saved;
  };

  const handleAddFiles = async () => {
    if (isTauriRuntime()) {
      const picked = await pickAssetFiles();
      if (!picked.length) return;
      setBusy(true);
      try {
        if (!(await ensureSavedBeforeAssetMutation())) return;
        const res = await importAssetFiles(
          doc.workspace_dir,
          picked,
          convertWebpOnImport,
          activeSubdir,
          webpLossless,
        );
        await onSyncDocument(res.document);
        onNotify(
          `에셋 ${res.imported.length}개 입고 완료 (assets/${activeSubdir}/)${res.converted_webp > 0 ? ` · WebP ${res.converted_webp}개 변환, ${formatBytes(res.saved_bytes)} 절감` : ''}`,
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
      if (!(await ensureSavedBeforeAssetMutation())) return;
      const items = await Promise.all(
        arr.map(async (f) => ({
          filename: f.name,
          data_base64: await fileToBase64(f),
        })),
      );
      const res = await importAssetBytes(
        doc.workspace_dir,
        items,
        convertWebpOnImport,
        activeSubdir,
        webpLossless,
      );
      await onSyncDocument(res.document);
      onNotify(
        `에셋 ${res.imported.length}개 입고 완료 (assets/${activeSubdir}/)${res.converted_webp > 0 ? ` · WebP ${res.converted_webp}개 변환, ${formatBytes(res.saved_bytes)} 절감` : ''}`,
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
      if (!(await ensureSavedBeforeAssetMutation())) return;
      const report = await optimizeAssetsWebp(doc.workspace_dir, webpLossless);
      await onSyncDocument(report.document);
      const refNote =
        report.updated_files && report.updated_files.length > 0
          ? `, 본문 참조 ${report.updated_files.length}개 파일 갱신`
          : '';
      const modeLabel = webpLossless ? '무손실 WebP' : 'WebP(q=85)';
      onNotify(
        `${modeLabel} 최적화 완료: ${report.converted}개 변환 (${formatBytes(report.saved_bytes)} 절감${refNote})`,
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

  const handleConfirmRename = async (newName: string) => {
    if (!renaming) return;
    setBusy(true);
    try {
      if (!(await ensureSavedBeforeAssetMutation())) return;
      const rep = await renameAsset(doc.workspace_dir, renaming.path, newName);
      await onSyncDocument(rep.document);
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

  const handleConfirmDelete = async () => {
    if (!deleting) return;
    const asset = deleting;
    setBusy(true);
    try {
      if (!(await ensureSavedBeforeAssetMutation())) return;
      const rep = await deleteAsset(doc.workspace_dir, asset.path);
      await onSyncDocument(rep.document);
      setDeleting(null);
      onNotify(`에셋을 삭제했습니다: ${asset.name}.${asset.ext}`);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
  };

  const handleConfirmBatchDelete = async () => {
    if (selectedAssets.length === 0) return;
    const paths = selectedAssets.map((a) => a.path);
    setBusy(true);
    try {
      if (!(await ensureSavedBeforeAssetMutation())) return;
      const rep = await deleteAssetsBatch(doc.workspace_dir, paths);
      await onSyncDocument(rep.document);
      setSelectedPaths([]);
      setBatchDeleting(false);
      onNotify(`에셋 ${rep.count}개를 일괄 삭제했습니다.`);
    } catch (err) {
      onNotify(err instanceof Error ? err.message : String(err), true);
    } finally {
      setBusy(false);
    }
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
        <div className="detail-header-title">
          <h2>에셋</h2>
          <span className="save-state-text">
            {filtered.length === doc.assets.length
              ? `${doc.assets.length}개`
              : `${filtered.length} / ${doc.assets.length}개`}
          </span>
        </div>

        <div className="header-right" style={{ flexWrap: 'wrap' }}>
          {existingSubdirs.length > 1 && (
            <Select
              ariaLabel="에셋 하위 폴더 필터"
              style={{ width: 'auto', minWidth: 132, height: 34 }}
              value={effectiveSubdirFilter}
              options={filterSubdirOptions}
              onChange={(val) => {
                setSubdirFilter(val);
                resetScroll();
              }}
            />
          )}
          <div className="search-input-wrap" style={{ width: 200 }}>
            <Search size={14} className="search-input-icon" aria-hidden="true" />
            <input
              aria-label="에셋 검색"
              className="text-input"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                resetScroll();
              }}
              placeholder="파일명·경로·별칭 검색"
            />
            {query && (
              <button
                type="button"
                className="icon-mini search-input-clear"
                aria-label="검색어 지우기"
                onClick={() => {
                  setQuery('');
                  resetScroll();
                }}
              >
                <X size={13} />
              </button>
            )}
          </div>
          <Select
            ariaLabel="에셋 입고 하위 폴더"
            style={{ width: 'auto', minWidth: 128, height: 34 }}
            value={activeSubdir}
            options={importSubdirOptions}
            onChange={setActiveSubdir}
          />
          <button type="button" className="btn-primary" disabled={busy} onClick={handleAddFiles}>
            <Plus size={15} />
            <span>에셋 추가</span>
          </button>
        </div>
      </div>

      <div className="detail-subbar">
        <div className="header-cluster" style={{ gap: 14, flexWrap: 'wrap' }}>
          <div className="segmented" role="tablist" aria-label="에셋 보기 방식">
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewMode === 'grid'}
              onClick={() => {
                setViewMode('grid');
                resetScroll();
              }}
            >
              썸네일
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewMode === 'list'}
              onClick={() => {
                setViewMode('list');
                resetScroll();
              }}
            >
              목록
            </button>
          </div>
          <label className="prop-check">
            <input
              type="checkbox"
              checked={convertWebpOnImport}
              onChange={(e) => onChangeConvertWebp(e.target.checked)}
            />
            <span>입고 시 WebP 자동 변환</span>
          </label>
          <label
            className="prop-check"
            title="끄면 손실 WebP(q=85, PNG·BMP·JPG 변환), 켜면 무손실 WebP(PNG·BMP만 변환)"
          >
            <input
              type="checkbox"
              checked={webpLossless}
              onChange={(e) => onChangeWebpLossless(e.target.checked)}
            />
            <span>무손실 WebP</span>
          </label>
        </div>

        <div className="header-cluster" style={{ flexWrap: 'wrap' }}>
          {selectedAssets.length > 0 && (
            <div className="asset-batch-bar">
              <span className="save-state-text">{selectedAssets.length}개 선택</span>
              <button
                type="button"
                className="btn-ghost btn-compact"
                onClick={selectAllFiltered}
                title="현재 필터 결과 모두 선택"
              >
                <CheckSquare size={13} />
                <span>전체 선택</span>
              </button>
              <button
                type="button"
                className="btn-ghost btn-compact"
                onClick={() => setSelectedPaths([])}
              >
                해제
              </button>
              <button
                type="button"
                className="btn-subtle btn-compact"
                style={{ color: 'var(--danger)', borderColor: 'var(--danger)' }}
                disabled={busy}
                onClick={() => setBatchDeleting(true)}
              >
                <Trash2 size={13} />
                <span>선택 삭제 ({selectedAssets.length})</span>
              </button>
            </div>
          )}
          <button
            type="button"
            className="btn-subtle btn-compact"
            disabled={busy}
            onClick={handleOptimize}
          >
            <Sparkles size={14} />
            <span>WebP 일괄 최적화</span>
          </button>
        </div>
      </div>

      {filtered.length === 0 ? (
        <div className="asset-empty-drop">
          <div className="asset-empty-icon" aria-hidden="true">
            <Upload size={22} />
          </div>
          <p>
            {doc.assets.length === 0
              ? '이미지 파일을 이곳에 끌어다 놓거나 에셋 추가를 눌러 입고하세요'
              : '검색·폴더 필터 조건에 맞는 에셋이 없습니다'}
          </p>
          <span>
            PNG · JPG · WebP · GIF · 오디오/비디오 파일이 <code>assets/{activeSubdir}/</code>에
            정리됩니다.
          </span>
        </div>
      ) : viewMode === 'grid' ? (
        (() => {
          const innerWidth = Math.max(MIN_TILE_WIDTH, viewport.width - GRID_PADDING * 2);
          const cols = Math.max(
            1,
            Math.floor((innerWidth + GRID_GAP) / (MIN_TILE_WIDTH + GRID_GAP)),
          );
          const tileWidth = (innerWidth - GRID_GAP * (cols - 1)) / cols;
          const rowHeight = Math.ceil(tileWidth + TILE_META_HEIGHT) + GRID_GAP;
          const totalRows = Math.ceil(filtered.length / cols);
          const totalHeight = Math.max(0, totalRows * rowHeight - GRID_GAP);
          const startRow = Math.max(0, Math.floor(scrollTop / rowHeight) - 3);
          const endRow = Math.min(
            totalRows,
            Math.ceil((scrollTop + Math.max(viewport.height, 600)) / rowHeight) + 3,
          );
          const rows: number[] = [];
          for (let r = startRow; r < endRow; r += 1) rows.push(r);

          return (
            <div
              ref={setScrollEl}
              className="asset-grid-scroll"
              onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
            >
              <div style={{ position: 'relative', height: totalHeight }}>
                {rows.map((rowIdx) => {
                  const rowItems = filtered.slice(rowIdx * cols, (rowIdx + 1) * cols);
                  return (
                    <div
                      key={rowIdx}
                      style={{
                        position: 'absolute',
                        top: rowIdx * rowHeight,
                        left: 0,
                        right: 0,
                        display: 'grid',
                        gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`,
                        gap: GRID_GAP,
                      }}
                    >
                      {rowItems.map((a) => {
                        const lowerExt = a.ext.toLowerCase();
                        const isAudio = AUDIO_EXTS.has(lowerExt);
                        const isVideo = VIDEO_EXTS.has(lowerExt);
                        const isSelected = selectedSet.has(a.path);
                        return (
                          <div
                            key={a.path}
                            className={`asset-tile${isSelected ? ' selected' : ''}`}
                          >
                            <div className="asset-tile-media">
                              <input
                                type="checkbox"
                                className="asset-select-check"
                                aria-label={`${a.name}.${a.ext} 선택`}
                                checked={isSelected}
                                onChange={() => toggleSelectPath(a.path)}
                              />
                              <button
                                type="button"
                                className="asset-thumb-btn"
                                aria-label={`${a.name}.${a.ext} 원본 미리보기`}
                                title="원본 크게 보기"
                                onClick={() => setPreviewing(a)}
                              >
                                {isAudio || isVideo ? (
                                  <div
                                    className="asset-thumb"
                                    style={{
                                      display: 'flex',
                                      flexDirection: 'column',
                                      alignItems: 'center',
                                      justifyContent: 'center',
                                      gap: 8,
                                      color: 'var(--ink-muted)',
                                      background: 'var(--bg-subtle)',
                                    }}
                                  >
                                    {isAudio ? <Music size={28} /> : <Film size={28} />}
                                    <span className="doc-kind-text">{a.ext.toUpperCase()}</span>
                                  </div>
                                ) : (
                                  <img
                                    className="asset-thumb"
                                    src={thumbUrl(doc.workspace_dir, a.path, a.size_bytes)}
                                    alt={a.name}
                                    loading="lazy"
                                    decoding="async"
                                  />
                                )}
                              </button>
                            </div>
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
                                    onClick={() => setRenaming(a)}
                                  >
                                    <PenSquare size={13} />
                                  </button>
                                  <button
                                    type="button"
                                    className="icon-mini danger"
                                    title="에셋 삭제"
                                    aria-label={`${a.name} 삭제`}
                                    onClick={() => setDeleting(a)}
                                  >
                                    <Trash2 size={13} />
                                  </button>
                                </div>
                              </div>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  );
                })}
              </div>
            </div>
          );
        })()
      ) : (
        (() => {
          const totalHeight = filtered.length * LIST_ROW_STEP;
          const startIdx = Math.max(0, Math.floor(scrollTop / LIST_ROW_STEP) - 6);
          const endIdx = Math.min(
            filtered.length,
            Math.ceil((scrollTop + Math.max(viewport.height, 600)) / LIST_ROW_STEP) + 6,
          );
          const visibleList = filtered.slice(startIdx, endIdx);

          return (
            <div
              ref={setScrollEl}
              className="sheet-scroll"
              onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
            >
              <div style={{ position: 'relative', height: totalHeight }}>
                {visibleList.map((a, offset) => {
                  const idx = startIdx + offset;
                  const isSelected = selectedSet.has(a.path);
                  return (
                    <div
                      key={a.path}
                      className="recent-row"
                      style={{
                        position: 'absolute',
                        top: idx * LIST_ROW_STEP,
                        left: 0,
                        right: 0,
                        cursor: 'default',
                      }}
                    >
                      <input
                        type="checkbox"
                        aria-label={`${a.name}.${a.ext} 선택`}
                        checked={isSelected}
                        onChange={() => toggleSelectPath(a.path)}
                      />
                      <div className="list-item-main">
                        <span className="recent-name">
                          {a.name}.{a.ext}
                        </span>
                        <span className="recent-path">
                          {a.path}
                          {a.aliases && a.aliases.length > 0
                            ? ` · 별칭: ${a.aliases.join(', ')}`
                            : ''}
                        </span>
                      </div>
                      <div className="recent-right">
                        <span className="recent-meta">{formatBytes(a.size_bytes)}</span>
                        <button
                          type="button"
                          className="icon-mini"
                          title="원본 미리보기"
                          aria-label={`${a.name} 원본 미리보기`}
                          onClick={() => setPreviewing(a)}
                        >
                          <Eye size={14} />
                        </button>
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
                          onClick={() => setRenaming(a)}
                        >
                          <PenSquare size={14} />
                        </button>
                        <button
                          type="button"
                          className="icon-mini danger"
                          title="삭제"
                          aria-label={`${a.name} 삭제`}
                          onClick={() => setDeleting(a)}
                        >
                          <Trash2 size={14} />
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          );
        })()
      )}

      {previewing && (
        <AssetPreviewModal
          workspaceDir={doc.workspace_dir}
          asset={previewing}
          onCopyTag={(a) => void handleCopyTag(a)}
          onClose={() => setPreviewing(null)}
        />
      )}

      {renaming && (
        <AssetRenameModal
          asset={renaming}
          busy={busy}
          onConfirm={handleConfirmRename}
          onClose={() => setRenaming(null)}
        />
      )}

      {deleting && (
        <AssetDeleteModal
          asset={deleting}
          busy={busy}
          onConfirm={handleConfirmDelete}
          onClose={() => setDeleting(null)}
        />
      )}

      {batchDeleting && selectedAssets.length > 0 && (
        <AssetBatchDeleteModal
          assets={selectedAssets}
          busy={busy}
          onConfirm={handleConfirmBatchDelete}
          onClose={() => setBatchDeleting(false)}
        />
      )}
    </div>
  );
}
