import { useEffect, useState } from 'react';
import { searchDanbooru } from '../lib/api';
import type { AssetEntry, AssetWizardAnalysis, DanbooruTagHit } from '../lib/types';
import { Modal } from './Modal';
import { Select } from './Select';

interface AssetRenameModalProps {
  asset: AssetEntry;
  busy: boolean;
  onConfirm: (newName: string) => Promise<void>;
  onClose: () => void;
}

export function AssetRenameModal({ asset, busy, onConfirm, onClose }: AssetRenameModalProps) {
  const [draft, setDraft] = useState(asset.name);
  const [tagHints, setTagHints] = useState<DanbooruTagHit[]>([]);

  useEffect(() => {
    const lastSeg =
      draft
        .split(/[_\-\s]+/)
        .pop()
        ?.trim() ?? '';
    if (lastSeg.length < 2) {
      setTagHints([]);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void searchDanbooru(lastSeg, 6)
        .then((hits) => {
          if (!cancelled) setTagHints(hits);
        })
        .catch(() => {});
    }, 180);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [draft]);

  const appendTagToRename = (tag: string) => {
    setDraft((prev) => prev.replace(/[^_\-\s]*$/, tag) || tag);
  };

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
      {tagHints.length > 0 && (
        <div className="field-row">
          <label>Danbooru 태그 추천 (클릭해 적용)</label>
          <div className="danbooru-chips">
            {tagHints.map((h) => (
              <button
                key={`${h.id}-${h.name}`}
                type="button"
                className="var-jump-btn"
                onClick={() => appendTagToRename(h.name)}
              >
                {h.name}
              </button>
            ))}
          </div>
        </div>
      )}
    </Modal>
  );
}

interface AssetWizardModalProps {
  wizard: AssetWizardAnalysis;
  target: 'global_note' | 'lorebook';
  busy: boolean;
  onChangeTarget: (target: 'global_note' | 'lorebook') => void;
  onApply: () => void;
  onClose: () => void;
}

export function AssetWizardModal({
  wizard,
  target,
  busy,
  onChangeTarget,
  onApply,
  onClose,
}: AssetWizardModalProps) {
  return (
    <Modal
      title="에셋 출력식 마법사"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn-ghost" onClick={onClose}>
            닫기
          </button>
          {wizard.matched_files.length > 0 && (
            <button type="button" className="btn-primary" disabled={busy} onClick={onApply}>
              규칙 반영
            </button>
          )}
        </>
      }
    >
      {wizard.matched_files.length === 0 ? (
        <p>assets/other/ 경로에 분석 가능한 이미지 파일이 없습니다.</p>
      ) : (
        <>
          <p style={{ margin: 0, color: 'var(--ink-muted)' }}>
            구분자 <strong>{wizard.delimiter || '(없음)'}</strong> 기준으로{' '}
            {wizard.matched_files.length}개 에셋을 {wizard.segment_count}개 차원으로 분류했습니다.
          </p>
          <div className="field-row">
            <label htmlFor="wiz-target">삽입 대상</label>
            <Select
              id="wiz-target"
              value={target}
              options={[
                { value: 'global_note', label: '글로벌 노트 (global-note.md)' },
                { value: 'lorebook', label: '전용 상시 로어북 (에셋 출력 규칙)' },
              ]}
              onChange={(val) => onChangeTarget(val as 'global_note' | 'lorebook')}
            />
          </div>
          <div className="field-row">
            <label>생성될 출력 규칙 블록</label>
            <pre className="regex-output" style={{ maxHeight: 260, overflow: 'auto' }}>
              {wizard.generated_block}
            </pre>
          </div>
        </>
      )}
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
