import { Copy } from 'lucide-react';
import { useState } from 'react';
import { assetUrl } from '../lib/api';
import type { AssetEntry } from '../lib/types';
import { Modal } from './Modal';

const AUDIO_EXTS = new Set(['mp3', 'ogg', 'wav', 'flac', 'm4a', 'aac']);
const VIDEO_EXTS = new Set(['mp4', 'webm', 'mov', 'mkv']);

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(2)} MB`;
}

interface AssetRenameModalProps {
  asset: AssetEntry;
  busy: boolean;
  onConfirm: (newName: string) => Promise<void>;
  onClose: () => void;
}

export function AssetRenameModal({ asset, busy, onConfirm, onClose }: AssetRenameModalProps) {
  const [draft, setDraft] = useState(asset.name);

  return (
    <Modal
      title="에셋 이름 변경"
      onClose={onClose}
      onSubmit={(e) => {
        e.preventDefault();
        if (draft.trim()) void onConfirm(draft.trim());
      }}
      footer={
        <>
          <button type="button" className="btn-ghost" onClick={onClose}>
            취소
          </button>
          <button type="submit" className="btn-primary" disabled={busy || !draft.trim()}>
            이름 변경
          </button>
        </>
      }
    >
      <div className="field-row">
        <label htmlFor="asset-rename-input">새 이름 (확장자 .{asset.ext} 유지)</label>
        <input
          id="asset-rename-input"
          className="text-input mono"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
      </div>
    </Modal>
  );
}

interface AssetDeleteModalProps {
  asset: AssetEntry;
  busy: boolean;
  onConfirm: () => Promise<void>;
  onClose: () => void;
}

export function AssetDeleteModal({ asset, busy, onConfirm, onClose }: AssetDeleteModalProps) {
  return (
    <Modal
      title="에셋 삭제"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn-ghost" onClick={onClose}>
            취소
          </button>
          <button
            type="button"
            className="btn-primary"
            style={{ background: 'var(--danger)', borderColor: 'var(--danger)' }}
            disabled={busy}
            onClick={() => void onConfirm()}
          >
            {busy ? '삭제 중...' : '영구 삭제'}
          </button>
        </>
      }
    >
      <p style={{ margin: 0 }}>
        <strong>
          {asset.name}.{asset.ext}
        </strong>{' '}
        파일을 공방 디스크에서 영구 삭제합니다.
      </p>
      <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 13 }}>
        경로: <code>{asset.path}</code> (본문의 <code>{`{{raw::${asset.name}}}`}</code> 참조는
        자동으로 제거되지 않습니다.)
      </p>
    </Modal>
  );
}

interface AssetBatchDeleteModalProps {
  assets: AssetEntry[];
  busy: boolean;
  onConfirm: () => Promise<void>;
  onClose: () => void;
}

export function AssetBatchDeleteModal({
  assets,
  busy,
  onConfirm,
  onClose,
}: AssetBatchDeleteModalProps) {
  return (
    <Modal
      title={`선택한 에셋 ${assets.length}개 일괄 삭제`}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn-ghost" onClick={onClose}>
            취소
          </button>
          <button
            type="button"
            className="btn-primary"
            style={{ background: 'var(--danger)', borderColor: 'var(--danger)' }}
            disabled={busy}
            onClick={() => void onConfirm()}
          >
            {busy ? '삭제 중...' : `${assets.length}개 영구 삭제`}
          </button>
        </>
      }
    >
      <p style={{ margin: 0 }}>
        선택한 에셋 <strong>{assets.length}개</strong>를 공방 디스크에서 영구 삭제합니다. 본문의{' '}
        <code>{'{{raw::...}}'}</code> 참조는 자동으로 제거되지 않습니다.
      </p>
      <div className="regex-output" style={{ maxHeight: 180, overflowY: 'auto' }}>
        {assets
          .slice(0, 20)
          .map((a) => `${a.path} (${formatBytes(a.size_bytes)})`)
          .join('\n')}
        {assets.length > 20 ? `\n... 외 ${assets.length - 20}개` : ''}
      </div>
    </Modal>
  );
}

interface AssetPreviewModalProps {
  workspaceDir: string;
  asset: AssetEntry;
  onCopyTag: (asset: AssetEntry) => void;
  onClose: () => void;
}

export function AssetPreviewModal({
  workspaceDir,
  asset,
  onCopyTag,
  onClose,
}: AssetPreviewModalProps) {
  const lowerExt = asset.ext.toLowerCase();
  const isAudio = AUDIO_EXTS.has(lowerExt);
  const isVideo = VIDEO_EXTS.has(lowerExt);
  const src = assetUrl(workspaceDir, asset.path);

  return (
    <Modal
      title={`${asset.name}.${asset.ext}`}
      wide
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn-subtle" onClick={() => onCopyTag(asset)}>
            <Copy size={14} />
            <span>{`{{raw::${asset.name}}} 복사`}</span>
          </button>
          <button type="button" className="btn-primary" onClick={onClose}>
            닫기
          </button>
        </>
      }
    >
      <div className="asset-preview-stage">
        {isAudio ? (
          // biome-ignore lint/a11y/useMediaCaption: local character audio asset preview
          <audio className="asset-preview-media" controls src={src} />
        ) : isVideo ? (
          // biome-ignore lint/a11y/useMediaCaption: local character video asset preview
          <video className="asset-preview-media" controls src={src} />
        ) : (
          <img className="asset-preview-img" src={src} alt={asset.name} />
        )}
      </div>
      <div className="asset-preview-meta">
        <span>
          경로: <code>{asset.path}</code>
        </span>
        <span>크기: {formatBytes(asset.size_bytes)}</span>
        <span>형식: {asset.ext.toUpperCase()}</span>
        {asset.aliases && asset.aliases.length > 0 && (
          <span>
            별칭: <code>{asset.aliases.join(', ')}</code>
          </span>
        )}
      </div>
    </Modal>
  );
}
