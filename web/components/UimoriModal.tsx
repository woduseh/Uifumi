import { Radio, Send } from 'lucide-react';
import { useState } from 'react';
import type { UimoriConfig, UimoriLinkState } from '../lib/types';
import { liveLinkBlockReason } from '../lib/uimori';
import { Modal } from './Modal';

interface UimoriModalProps {
  config: UimoriConfig;
  link: UimoriLinkState | null;
  liveLinkEnabled: boolean;
  hasEnvToken?: boolean;
  busy: boolean;
  hasWorkspace: boolean;
  onToggleLiveLink: (enabled: boolean) => void;
  onSave: (next: UimoriConfig) => void;
  onSaveAndPush: (next: UimoriConfig) => void;
  onClose: () => void;
}

export function UimoriModal({
  config,
  link,
  liveLinkEnabled,
  hasEnvToken = false,
  busy,
  hasWorkspace,
  onToggleLiveLink,
  onSave,
  onSaveAndPush,
  onClose,
}: UimoriModalProps) {
  const [url, setUrl] = useState(config.url);
  const [accessToken, setAccessToken] = useState(config.accessToken);
  const [createChat, setCreateChat] = useState(config.createChat);
  const blocked = liveLinkBlockReason(link?.persona_sync);

  const nextConfig: UimoriConfig = {
    url: url.trim() || 'http://127.0.0.1:4310',
    accessToken: accessToken.trim(),
    createChat,
  };

  return (
    <Modal
      title="Uimori 연결 및 Live Link 설정"
      onClose={onClose}
      onSubmit={(e) => {
        e.preventDefault();
        if (hasWorkspace) {
          onSaveAndPush(nextConfig);
        } else {
          onSave(nextConfig);
          onClose();
        }
      }}
      footer={
        <>
          <button
            type="button"
            className="btn-ghost"
            onClick={() => {
              onSave(nextConfig);
              onClose();
            }}
          >
            설정만 저장
          </button>
          {hasWorkspace && (
            <button type="submit" className="btn-primary" disabled={busy}>
              <Send size={14} />
              <span>{busy ? '반영 중...' : '저장 후 지금 반영'}</span>
            </button>
          )}
        </>
      }
    >
      <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
        새 항목은 Uimori가 지원하지 않는 기능이 있어도 등록하며, 해당 항목은 등록 후 알려드립니다.
        Risu 형식으로 저장된 항목은 <kbd>Ctrl+Shift+E</kbd>로 같은 ID에 변경 사항을 반영할 수
        있습니다.
      </p>

      {link && (
        <div className="diag-item diag-item-static">
          <div className="diag-head">
            <span style={{ fontWeight: 600 }}>
              <Radio size={13} style={{ verticalAlign: '-2px', marginRight: 5 }} />
              {blocked ? '등록됨' : '연결됨'} · {link.title}
            </span>
            <span className="diag-file">
              {link.resource_kind} · r{link.last_revision ?? 1}
            </span>
          </div>
          <span style={{ fontSize: 'var(--text-sm)', color: 'var(--ink-muted)' }}>
            대상 ID: <code>{link.target_id}</code> ({link.base_url})
          </span>
        </div>
      )}

      <div className="field-row">
        <label htmlFor="uimori-url">Uimori 서버 주소</label>
        <input
          id="uimori-url"
          className="text-input mono"
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder="예: http://127.0.0.1:4310 또는 https://uimori.example.ts.net"
        />
      </div>

      <div className="field-row">
        <label htmlFor="uimori-token">접속 토큰 (원격·인증 모드 사용 시에만 입력)</label>
        <input
          id="uimori-token"
          type="password"
          className="text-input mono"
          value={accessToken}
          onChange={(e) => setAccessToken(e.target.value)}
          placeholder={
            hasEnvToken
              ? '환경변수(UIMORI_ACCESS_TOKEN)가 자동 사용됩니다 (덮어쓸 때만 입력)'
              : '로컬 단독 실행 시 비워 두세요'
          }
        />
      </div>

      <label className="prop-check">
        <input
          type="checkbox"
          checked={createChat}
          onChange={(e) => setCreateChat(e.target.checked)}
        />
        <span>새 봇 등록 시 대화방 자동 생성</span>
      </label>

      {hasWorkspace && (
        <label className="prop-check">
          <input
            type="checkbox"
            checked={liveLinkEnabled && !blocked}
            disabled={Boolean(blocked)}
            onChange={(e) => onToggleLiveLink(e.target.checked)}
          />
          <span>
            {blocked ?? 'Live Link 사용 시 저장할 때마다 Uimori 서재에 자동으로 반영합니다.'}
          </span>
        </label>
      )}
    </Modal>
  );
}
