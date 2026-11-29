import { Radio, Send, X } from 'lucide-react';
import { useState } from 'react';
import type { UimoriConfig, UimoriLinkState } from '../lib/types';

interface UimoriModalProps {
  config: UimoriConfig;
  link: UimoriLinkState | null;
  liveLinkEnabled: boolean;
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

  const nextConfig: UimoriConfig = {
    url: url.trim() || 'http://127.0.0.1:4310',
    accessToken: accessToken.trim(),
    createChat,
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-panel" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <h2>Uimori 연결 및 Live Link 설정</h2>
          <button type="button" className="icon-mini" aria-label="닫기" onClick={onClose}>
            <X size={16} />
          </button>
        </div>

        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (hasWorkspace) {
              onSaveAndPush(nextConfig);
            } else {
              onSave(nextConfig);
              onClose();
            }
          }}
        >
          <div className="modal-body">
            <p style={{ margin: 0, color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
              실행 중인 Uimori 서버 주소를 연결하면 최초 반영 이후부터 동일 항목에 에셋 재업로드
              없이 인플레이스 고속 동기화됩니다. (단축키 <kbd>Ctrl+Shift+E</kbd>)
            </p>

            {link && (
              <div className="diag-item" style={{ cursor: 'default' }}>
                <div className="diag-head">
                  <span style={{ fontWeight: 600 }}>
                    <Radio size={13} style={{ verticalAlign: '-2px', marginRight: 5 }} />
                    연결됨: {link.title}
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
                placeholder="로컬 단독 실행 시 비워 두세요"
              />
            </div>

            <label className="prop-check">
              <input
                type="checkbox"
                checked={createChat}
                onChange={(e) => setCreateChat(e.target.checked)}
              />
              <span>최초 캐릭터(.charx) 반영 시 새 대화방 자동 생성</span>
            </label>

            {hasWorkspace && (
              <label className="prop-check">
                <input
                  type="checkbox"
                  checked={liveLinkEnabled}
                  onChange={(e) => onToggleLiveLink(e.target.checked)}
                />
                <span>Live Link 자동 핫리로드 (저장 시 Uimori 서재에 즉시 인플레이스 동기화)</span>
              </label>
            )}
          </div>

          <div className="modal-footer">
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
          </div>
        </form>
      </div>
    </div>
  );
}
