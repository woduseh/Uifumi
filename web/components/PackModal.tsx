import type { FormEvent } from 'react';
import { isTauriRuntime, pickPath } from '../lib/api';
import type { WorkspaceDocument } from '../lib/types';
import { Modal } from './Modal';

interface PackModalProps {
  doc: WorkspaceDocument;
  packPath: string;
  busy: boolean;
  onChangePackPath: (val: string) => void;
  onSubmit: (e: FormEvent) => void;
  onClose: () => void;
}

export function PackModal({
  doc,
  packPath,
  busy,
  onChangePackPath,
  onSubmit,
  onClose,
}: PackModalProps) {
  return (
    <Modal
      title={`아카이브로 제본 (.${doc.kind})`}
      onClose={onClose}
      onSubmit={onSubmit}
      footer={
        <>
          <button type="button" className="btn-ghost" onClick={onClose}>
            취소
          </button>
          <button type="submit" className="btn-primary" disabled={busy}>
            {busy ? '제본 중...' : '제본 실행'}
          </button>
        </>
      }
    >
      <div className="field-row">
        <label htmlFor="pack-out-input">출력 파일 경로</label>
        <div className="field-inline">
          <input
            id="pack-out-input"
            className="text-input mono"
            value={packPath}
            onChange={(e) => onChangePackPath(e.target.value)}
          />
          {isTauriRuntime() && (
            <button
              type="button"
              className="btn-subtle"
              onClick={async () => {
                const picked = await pickPath({
                  save: true,
                  defaultName: `${doc.manifest.name || 'output'}.${doc.kind}`,
                });
                if (picked) onChangePackPath(picked);
              }}
            >
              찾아보기
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}
