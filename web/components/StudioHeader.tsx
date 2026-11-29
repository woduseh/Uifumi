import {
  AlertTriangle,
  Archive,
  BookOpen,
  Eye,
  FolderOpen,
  Moon,
  MoreHorizontal,
  Search,
  Sun,
  Terminal,
} from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { DiagnosisReport, WorkspaceDocument } from '../lib/types';

interface StudioHeaderProps {
  doc: WorkspaceDocument | null;
  saveState: 'saved' | 'saving' | 'dirty';
  theme: 'light' | 'dark';
  previewOpen: boolean;
  diagnosticsOpen: boolean;
  onboardingOpen: boolean;
  diagnosis: DiagnosisReport | null;
  onGoHome: () => void;
  onRename: (name: string) => void;
  onTogglePreview: () => void;
  onToggleDiagnostics: () => void;
  onToggleOnboarding: () => void;
  onOpenPalette: () => void;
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
  diagnosis,
  onGoHome,
  onRename,
  onTogglePreview,
  onToggleDiagnostics,
  onToggleOnboarding,
  onOpenPalette,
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
    window.addEventListener('mousedown', onDown);
    return () => window.removeEventListener('mousedown', onDown);
  }, [menuOpen]);

  const issueCount = (diagnosis?.error_count ?? 0) + (diagnosis?.warning_count ?? 0);

  return (
    <header className="studio-header">
      <div className="header-left">
        <button type="button" className="brand-mark" onClick={onGoHome} title="작업대 홈으로 이동">
          <svg width="24" height="24" viewBox="0 0 72 72" fill="none" aria-hidden="true">
            <rect width="72" height="72" rx="14" fill="#262225" />
            <rect
              x="7"
              y="7"
              width="58"
              height="58"
              rx="10"
              stroke="var(--gold-accent)"
              strokeWidth="3"
            />
            <rect x="17" y="14" width="38" height="44" rx="4" fill="#F6F3ED" />
            <rect x="17" y="14" width="7" height="44" rx="2" fill="#D4C8BA" />
            <path d="M40 14H49V42L44.5 37.5L40 42V14Z" fill="#7D92CC" />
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
            <span className="doc-kind-text">{doc.kind.toUpperCase()}</span>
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
              title="진단 및 시뮬레이션실 (F6)"
            >
              <AlertTriangle size={16} />
              <span className="hide-narrow">진단</span>
              {issueCount > 0 && <span>{issueCount}</span>}
            </button>

            <button
              type="button"
              className={`btn-ghost${previewOpen ? ' active' : ''}`}
              onClick={onTogglePreview}
              title="실시간 미리보기 (F5)"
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
          <button
            type="button"
            className={`btn-ghost${onboardingOpen ? ' active' : ''}`}
            onClick={onToggleOnboarding}
            title="공방 안내 및 MCP 설정"
          >
            <BookOpen size={16} />
            <span className="hide-narrow">안내</span>
          </button>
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
