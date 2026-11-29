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
import { useEffect, useRef, useState } from 'react';
import type {
  DiagnosisReport,
  SaveState,
  ThemeMode,
  UimoriLinkState,
  WorkspaceDocument,
} from '../lib/types';

interface StudioHeaderProps {
  doc: WorkspaceDocument | null;
  saveState: SaveState;
  theme: ThemeMode;
  previewOpen: boolean;
  diagnosticsOpen: boolean;
  onboardingOpen: boolean;
  pushingUimori: boolean;
  uimoriLink: UimoriLinkState | null;
  liveLinkEnabled: boolean;
  diagnosis: DiagnosisReport | null;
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

export function StudioHeader({
  doc,
  saveState,
  theme,
  previewOpen,
  diagnosticsOpen,
  onboardingOpen,
  pushingUimori,
  uimoriLink,
  liveLinkEnabled,
  diagnosis,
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

  const issueCount = (diagnosis?.error_count ?? 0) + (diagnosis?.warning_count ?? 0);

  return (
    <header className="studio-header">
      <div className="header-left">
        <button type="button" className="brand-mark" onClick={onGoHome} title="작업대 홈으로 이동">
          <svg width="24" height="24" viewBox="0 0 72 72" fill="none" aria-hidden="true">
            <rect width="72" height="72" rx="14" fill="#14141b" />
            <rect x="7" y="7" width="58" height="58" rx="10" stroke="#ecd3ad" strokeWidth="3" />
            <rect x="17" y="14" width="38" height="44" rx="4" fill="#f1e2d5" />
            <rect x="17" y="14" width="7" height="44" rx="2" fill="#cbbba8" />
            <path d="M40 14H49V42L44.5 37.5L40 42V14Z" fill="#7d92cc" />
          </svg>
          <span>Uifumi</span>
        </button>

        {doc && (
          <>
            <span className="header-divider" aria-hidden="true" />
            <input
              aria-label="작품 이름"
              className="doc-title-input"
              value={doc.manifest.name}
              onChange={(e) => onRename(e.target.value)}
            />
            <span className="doc-kind-text header-doc-kind">{doc.kind.toUpperCase()}</span>
            <span className="save-state-text">
              {saveState === 'saving' ? '저장 중' : saveState === 'dirty' ? '변경 있음' : '저장됨'}
            </span>
          </>
        )}
      </div>

      <div className="header-right">
        {doc && (
          <>
            <button
              type="button"
              className="btn-ghost"
              onClick={onOpenPalette}
              title="빠른 항목 이동 (Ctrl+K)"
            >
              <Search size={16} />
              <span className="hide-narrow">빠른 이동</span>
            </button>

            <button
              type="button"
              className={`btn-ghost${diagnosticsOpen ? ' active' : ''}`}
              onClick={onToggleDiagnostics}
              title="진단 및 시뮬레이션 (F6)"
            >
              <AlertTriangle size={16} />
              <span className="hide-narrow">진단</span>
              {issueCount > 0 && <span>{issueCount}</span>}
            </button>

            <button
              type="button"
              className={`btn-ghost${previewOpen ? ' active' : ''}`}
              onClick={onTogglePreview}
              title="첫 메시지 전체화면 미리보기 (F5)"
            >
              <Eye size={16} />
              <span className="hide-narrow">미리보기</span>
            </button>

            <div className="menu-anchor" ref={menuRef}>
              <button
                type="button"
                className="btn-ghost"
                aria-label="외부 도구 메뉴"
                aria-expanded={menuOpen}
                onClick={() => setMenuOpen((v) => !v)}
              >
                <MoreHorizontal size={18} />
              </button>
              {menuOpen && (
                <div className="menu-popover" role="menu">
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

            {uimoriLink && (
              <button
                type="button"
                className={`btn-ghost hide-narrow${liveLinkEnabled ? ' active' : ''}`}
                onClick={onToggleLiveLink}
                title={
                  liveLinkEnabled
                    ? `Live Link 켜짐 (${uimoriLink.title} r${uimoriLink.last_revision ?? 1}) — 저장 시 자동 반영`
                    : 'Live Link 켜기 (저장 시 Uimori 서재에 즉시 인플레이스 반영)'
                }
              >
                <Radio size={14} />
                <span>Live{uimoriLink.last_revision ? ` r${uimoriLink.last_revision}` : ''}</span>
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
              <Archive size={16} />
              <span>제본</span>
            </button>
          </>
        )}

        {!doc && (
          <>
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
              <BookOpen size={16} />
              <span className="hide-narrow">안내</span>
            </button>
          </>
        )}

        <button
          type="button"
          className="btn-ghost"
          aria-label={theme === 'light' ? '다크 테마로 전환' : '라이트 테마로 전환'}
          onClick={onToggleTheme}
        >
          {theme === 'light' ? <Moon size={16} /> : <Sun size={16} />}
        </button>
      </div>
    </header>
  );
}
