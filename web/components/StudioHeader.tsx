import {
  AlertTriangle,
  Archive,
  BookOpen,
  Eye,
  FolderOpen,
  GitCompare,
  Moon,
  MoreHorizontal,
  Radio,
  Search,
  Send,
  Settings2,
  Sun,
  Terminal,
} from 'lucide-react';
import { memo, useEffect, useRef, useState } from 'react';
import { isTauriRuntime } from '../lib/api';
import type { ArtifactKind, SaveState, ThemeMode, UimoriLinkState } from '../lib/types';
import { liveLinkBlockReason } from '../lib/uimori';
import { WindowControls } from './WindowControls';

interface StudioHeaderProps {
  hasDoc: boolean;
  docName: string;
  docKind: ArtifactKind | null;
  saveState: SaveState;
  theme: ThemeMode;
  previewOpen: boolean;
  diagnosticsOpen: boolean;
  onboardingOpen: boolean;
  pushingUimori: boolean;
  uimoriLink: UimoriLinkState | null;
  liveLinkEnabled: boolean;
  errorCount: number;
  warningCount: number;
  onGoHome: () => void;
  onRename: (name: string) => void;
  onTogglePreview: () => void;
  onToggleDiagnostics: () => void;
  onToggleOnboarding: () => void;
  onOpenPalette: () => void;
  onOpenDiff: () => void;
  onPushUimori: () => void;
  onToggleLiveLink: () => void;
  onOpenUimoriSettings: () => void;
  onPack: () => void;
  onToggleTheme: () => void;
  onOpenExternal: (target: 'explorer' | 'terminal' | 'antigravity') => void;
}

export const StudioHeader = memo(function StudioHeader({
  hasDoc,
  docName,
  docKind,
  saveState,
  theme,
  previewOpen,
  diagnosticsOpen,
  onboardingOpen,
  pushingUimori,
  uimoriLink,
  liveLinkEnabled,
  errorCount,
  warningCount,
  onGoHome,
  onRename,
  onTogglePreview,
  onToggleDiagnostics,
  onToggleOnboarding,
  onOpenPalette,
  onOpenDiff,
  onPushUimori,
  onToggleLiveLink,
  onOpenUimoriSettings,
  onPack,
  onToggleTheme,
  onOpenExternal,
}: StudioHeaderProps) {
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', onDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('mousedown', onDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [menuOpen]);

  const issueCount = errorCount + warningCount;
  const tauri = isTauriRuntime();
  const blocked = liveLinkBlockReason(uimoriLink?.persona_sync);

  return (
    <header
      className={`studio-header${tauri ? ' tauri-frameless' : ''}`}
      data-tauri-drag-region={tauri ? '' : undefined}
    >
      <div className="header-left" data-tauri-drag-region={tauri ? '' : undefined}>
        <button type="button" className="brand-mark" onClick={onGoHome} title="작업대 홈으로 이동">
          <svg width="24" height="24" viewBox="0 0 72 72" fill="none" aria-hidden="true">
            <rect width="72" height="72" rx="16" fill="#111827" />
            <rect
              x="7"
              y="7"
              width="58"
              height="58"
              rx="11"
              stroke="rgba(255,255,255,0.18)"
              strokeWidth="2.5"
            />
            <rect x="17" y="14" width="38" height="44" rx="5" fill="#f8fafc" />
            <rect x="17" y="14" width="7" height="44" rx="2.5" fill="#cbd5e1" />
            <path d="M40 14H49V43L44.5 38.5L40 43V14Z" fill="#2563eb" />
          </svg>
          <span>Uifumi</span>
        </button>

        {hasDoc && docKind && (
          <>
            <span className="header-divider" aria-hidden="true" />
            <div className="doc-title-sizer" data-value={docName || '제목 없음'}>
              <input
                aria-label="작품 이름"
                size={1}
                className="doc-title-input"
                value={docName}
                placeholder="제목 없음"
                onChange={(e) => onRename(e.target.value)}
              />
            </div>
            <div className="doc-meta-inline">
              <span className="doc-kind-text">{docKind.toUpperCase()}</span>
              <span className="save-state-text">
                <span className={`status-dot ${saveState}`} aria-hidden="true" />
                {saveState === 'conflict'
                  ? '충돌 있음'
                  : saveState === 'saving'
                    ? '저장 중'
                    : saveState === 'dirty'
                      ? '변경 있음'
                      : '저장됨'}
              </span>
            </div>
          </>
        )}
      </div>

      <div className="header-drag-spacer" data-tauri-drag-region={tauri ? '' : undefined} />

      <div className="header-right" data-tauri-drag-region={tauri ? '' : undefined}>
        {hasDoc && (
          <>
            <div className="header-cluster">
              <button
                type="button"
                className="btn-ghost"
                onClick={onOpenPalette}
                title="빠른 항목 이동 (Ctrl+K)"
              >
                <Search size={15} />
                <span className="hide-narrow">빠른 이동</span>
                <kbd className="kbd-hint hide-medium">Ctrl K</kbd>
              </button>

              <button
                type="button"
                className={`btn-ghost${diagnosticsOpen ? ' active' : ''}`}
                onClick={onToggleDiagnostics}
                title="우측 진단 인스펙터 열기 · 전체화면 진단실 (F6)"
              >
                <AlertTriangle size={15} />
                <span className="hide-narrow">진단</span>
                {issueCount > 0 && (
                  <span className={`header-diag-count${errorCount > 0 ? ' has-error' : ''}`}>
                    {issueCount}
                  </span>
                )}
              </button>

              <button
                type="button"
                className={`btn-ghost${previewOpen ? ' active' : ''}`}
                onClick={onTogglePreview}
                title="우측 실시간 미리보기 열기 · 전체화면 미리보기 (F5)"
              >
                <Eye size={15} />
                <span className="hide-narrow">미리보기</span>
              </button>
            </div>

            <span className="header-divider" aria-hidden="true" />

            <div className="header-cluster">
              {uimoriLink && (
                <button
                  type="button"
                  className={`btn-ghost hide-narrow${liveLinkEnabled ? ' active' : ''}`}
                  onClick={blocked ? onOpenUimoriSettings : onToggleLiveLink}
                  title={
                    blocked ??
                    (liveLinkEnabled
                      ? `Live Link 켜짐 (${uimoriLink.title} r${uimoriLink.last_revision ?? 1}): 저장 시 자동 반영`
                      : 'Live Link 켜기 (저장 시 Uimori 서재에 즉시 인플레이스 반영)')
                  }
                >
                  <Radio size={14} />
                  <span>
                    {blocked
                      ? 'Live 중지됨'
                      : `Live${uimoriLink.last_revision ? ` r${uimoriLink.last_revision}` : ''}`}
                  </span>
                </button>
              )}

              <button
                type="button"
                className="btn-subtle hide-narrow"
                disabled={pushingUimori}
                onClick={onPushUimori}
                title="Uimori 서재로 바로 반영 (Ctrl+Shift+E)"
              >
                <Send size={14} />
                <span>{pushingUimori ? '반영 중...' : 'Uimori 반영'}</span>
              </button>

              <button
                type="button"
                className="btn-primary"
                onClick={onPack}
                title="아카이브로 제본 (Ctrl+E)"
              >
                <Archive size={15} />
                <span>제본</span>
              </button>
            </div>

            <span className="header-divider" aria-hidden="true" />
          </>
        )}

        {!hasDoc && (
          <div className="header-cluster">
            <button
              type="button"
              className="btn-ghost"
              onClick={onOpenDiff}
              title="두 아카이브 또는 공방 비교"
            >
              <GitCompare size={15} />
              <span className="hide-narrow">비교</span>
            </button>
            <button
              type="button"
              className={`btn-ghost${onboardingOpen ? ' active' : ''}`}
              onClick={onToggleOnboarding}
              title="공방 안내 및 MCP 설정"
            >
              <BookOpen size={15} />
              <span className="hide-narrow">안내</span>
            </button>
          </div>
        )}

        <div className="header-cluster">
          {hasDoc && (
            <div className="menu-anchor" ref={menuRef}>
              <button
                type="button"
                className={`btn-ghost btn-icon${menuOpen ? ' active' : ''}`}
                aria-label="외부 도구 및 추가 메뉴"
                aria-expanded={menuOpen}
                onClick={() => setMenuOpen((v) => !v)}
              >
                <MoreHorizontal size={17} />
              </button>
              {menuOpen && (
                <div className="menu-popover" role="menu">
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    disabled={pushingUimori}
                    onClick={() => {
                      onPushUimori();
                      setMenuOpen(false);
                    }}
                  >
                    <Send size={15} />
                    <span>{pushingUimori ? 'Uimori 반영 중...' : 'Uimori 서재로 반영'}</span>
                  </button>
                  {uimoriLink && !blocked && (
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      onClick={() => {
                        onToggleLiveLink();
                        setMenuOpen(false);
                      }}
                    >
                      <Radio size={15} />
                      <span>{liveLinkEnabled ? 'Live Link 끄기' : 'Live Link 켜기'}</span>
                    </button>
                  )}
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onOpenUimoriSettings();
                      setMenuOpen(false);
                    }}
                  >
                    <Settings2 size={15} />
                    <span>Uimori 연결 설정</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onOpenDiff();
                      setMenuOpen(false);
                    }}
                  >
                    <GitCompare size={15} />
                    <span>아카이브·공방 비교</span>
                  </button>
                  <hr className="menu-divider" />
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onOpenExternal('explorer');
                      setMenuOpen(false);
                    }}
                  >
                    <FolderOpen size={15} />
                    <span>탐색기에서 공방 열기</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onOpenExternal('terminal');
                      setMenuOpen(false);
                    }}
                  >
                    <Terminal size={15} />
                    <span>터미널에서 공방 열기</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onOpenExternal('antigravity');
                      setMenuOpen(false);
                    }}
                  >
                    <FolderOpen size={15} />
                    <span>Antigravity로 공방 열기</span>
                  </button>
                  <hr className="menu-divider" />
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      onToggleOnboarding();
                      setMenuOpen(false);
                    }}
                  >
                    <BookOpen size={15} />
                    <span>공방 안내 및 MCP 설정</span>
                  </button>
                </div>
              )}
            </div>
          )}

          <button
            type="button"
            className="btn-ghost btn-icon"
            aria-label={theme === 'light' ? '다크 테마로 전환' : '라이트 테마로 전환'}
            title={theme === 'light' ? '다크 테마로 전환' : '라이트 테마로 전환'}
            onClick={onToggleTheme}
          >
            {theme === 'light' ? <Moon size={16} /> : <Sun size={16} />}
          </button>
        </div>

        <WindowControls />
      </div>
    </header>
  );
});
