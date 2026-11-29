import { Send, X } from 'lucide-react';
import { useState } from 'react';
import type { UimoriConfig } from '../lib/types';

interface UimoriModalProps {
  config: UimoriConfig;
  busy: boolean;
  hasWorkspace: boolean;
  onSave: (next: UimoriConfig) => void;
  onSaveAndPush: (next: UimoriConfig) => void;
  onClose: () => void;
}

export function UimoriModal({
  config,
  busy,
  hasWorkspace,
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
          <h2>Uimori 연결 설정</h2>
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
              실행 중인 Uimori 서버 주소를 입력하면 현재 공방을 메모리에서 제본해 서재로 바로 반영할
              수 있습니다. (단축키 <kbd>Ctrl+Shift+E</kbd>)
            </p>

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
              <span>캐릭터(.charx) 반영 시 새 대화방 자동 생성</span>
            </label>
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
