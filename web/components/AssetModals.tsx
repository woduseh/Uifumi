import { useState } from 'react';
import type { AssetEntry } from '../lib/types';
import { Modal } from './Modal';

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
