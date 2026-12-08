import { useEffect, useState } from 'react';
import { isTauriRuntime } from '../lib/api';

export function WindowControls() {
  const [maximized, setMaximized] = useState(false);
  const tauri = isTauriRuntime();

  useEffect(() => {
    if (!tauri) return;
    let unlisten: (() => void) | null = null;
    let cancelled = false;

    void import('@tauri-apps/api/window')
      .then(async ({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        const sync = async () => {
          try {
            const next = await win.isMaximized();
            if (!cancelled) {
              setMaximized(next);
              document.documentElement.dataset.maximized = next ? '1' : '0';
            }
          } catch {
            // ignore window query error
          }
        };
        await sync();
        const stop = await win.onResized(() => {
          void sync();
        });
        if (cancelled) {
          stop();
        } else {
          unlisten = stop;
        }
      })
      .catch(() => {});

    return () => {
      cancelled = true;
      unlisten?.();
      delete document.documentElement.dataset.maximized;
    };
  }, [tauri]);

  if (!tauri) return null;

  const runWindowAction = (action: 'minimize' | 'toggleMaximize' | 'close') => {
    void import('@tauri-apps/api/window')
      .then(({ getCurrentWindow }) => {
        const win = getCurrentWindow();
        if (action === 'minimize') return win.minimize();
        if (action === 'toggleMaximize') return win.toggleMaximize();
        return win.close();
      })
      .catch(() => {});
  };

  return (
    <div className="window-controls" aria-label="창 제어">
      <button
        type="button"
        className="win-btn"
        aria-label="창 최소화"
        title="최소화"
        onClick={() => runWindowAction('minimize')}
      >
        <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
          <path d="M1 5.5H10" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
        </svg>
      </button>
      <button
        type="button"
        className="win-btn"
        aria-label={maximized ? '이전 크기로 복원' : '창 최대화'}
        title={maximized ? '복원' : '최대화'}
        onClick={() => runWindowAction('toggleMaximize')}
      >
        {maximized ? (
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
            <rect
              x="1.5"
              y="3"
              width="6.5"
              height="6.5"
              rx="1"
              stroke="currentColor"
              strokeWidth="1.15"
            />
            <path
              d="M3.5 3V2C3.5 1.72 3.72 1.5 4 1.5H9C9.28 1.5 9.5 1.72 9.5 2V7C9.5 7.28 9.28 7.5 9 7.5H8"
              stroke="currentColor"
              strokeWidth="1.15"
              strokeLinecap="round"
            />
          </svg>
        ) : (
          <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
            <rect
              x="1.5"
              y="1.5"
              width="8"
              height="8"
              rx="1"
              stroke="currentColor"
              strokeWidth="1.2"
            />
          </svg>
        )}
      </button>
      <button
        type="button"
        className="win-btn win-btn-close"
        aria-label="창 닫기"
        title="닫기"
        onClick={() => runWindowAction('close')}
      >
        <svg width="11" height="11" viewBox="0 0 11 11" fill="none" aria-hidden="true">
          <path
            d="M1.75 1.75L9.25 9.25M9.25 1.75L1.75 9.25"
            stroke="currentColor"
            strokeWidth="1.25"
            strokeLinecap="round"
          />
        </svg>
      </button>
    </div>
  );
}
