import { Search } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { StudioSection, WorkspaceDocument } from '../lib/types';

export interface PaletteEntry {
  id: string;
  title: string;
  subtitle: string;
  section: StudioSection;
  file?: string;
}

interface CommandPaletteProps {
  doc: WorkspaceDocument;
  onSelect: (entry: PaletteEntry) => void;
  onOpenDiagnostics: () => void;
  onClose: () => void;
}

export function CommandPalette({ doc, onSelect, onOpenDiagnostics, onClose }: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const [cursor, setCursor] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const backdropDownRef = useRef(false);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    inputRef.current?.focus();
    const onEscape = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onCloseRef.current();
      }
    };
    window.addEventListener('keydown', onEscape);
    return () => window.removeEventListener('keydown', onEscape);
  }, []);

  const entries = useMemo<PaletteEntry[]>(() => {
    const list: PaletteEntry[] = [
      { id: 'sec-overview', title: '개요', subtitle: '기본 정보 및 설명', section: 'overview' },
    ];
    if (doc.kind === 'charx') {
      list.push(
        {
          id: 'sec-personality',
          title: '성격',
          subtitle: 'personality.md',
          section: 'overview',
          file: 'personality.md',
        },
        {
          id: 'sec-scenario',
          title: '시나리오',
          subtitle: 'scenario.md',
          section: 'overview',
          file: 'scenario.md',
        },
        {
          id: 'sec-example',
          title: '대사 예시',
          subtitle: 'example-message.md',
          section: 'overview',
          file: 'example-message.md',
        },
        {
          id: 'sec-vars',
          title: '기본 변수',
          subtitle: 'variables.txt',
          section: 'overview',
          file: 'variables.txt',
        },
        {
          id: 'sec-first',
          title: '첫 메시지',
          subtitle: 'first-message.md',
          section: 'greetings',
          file: 'first-message.md',
        },
      );
      doc.greetings.forEach((g, idx) => {
        list.push({
          id: `greet-${g.id || idx}`,
          title: `대체 인사말 ${idx + 1}`,
          subtitle: g.file_path,
          section: 'greetings',
          file: g.file_path,
        });
      });
      list.push({
        id: 'sec-onboarding',
        title: '캐릭터 온보딩',
        subtitle: doc.onboarding ? 'onboarding/config.yaml' : '초기 설정 폼 / 커스텀 HTML',
        section: 'onboarding',
        file: 'onboarding/config.yaml',
      });
      if (doc.onboarding?.html) {
        list.push({
          id: 'sec-onboarding-html',
          title: '온보딩 HTML',
          subtitle: 'onboarding/index.html',
          section: 'onboarding',
          file: 'onboarding/index.html',
        });
      }
      if (doc.onboarding?.floating_button_html) {
        list.push({
          id: 'sec-onboarding-fab',
          title: '온보딩 플로팅 버튼 HTML',
          subtitle: 'onboarding/floating-button.html',
          section: 'onboarding',
          file: 'onboarding/floating-button.html',
        });
      }
    } else if (doc.kind === 'risum') {
      list.push({
        id: 'sec-vars',
        title: '기본 변수',
        subtitle: 'variables.txt',
        section: 'overview',
        file: 'variables.txt',
      });
    } else if (doc.kind === 'risup') {
      list.push({
        id: 'sec-jailbreak',
        title: '보조 / 탈옥 프롬프트',
        subtitle: 'jailbreak.md',
        section: 'overview',
        file: 'jailbreak.md',
      });
    }
    doc.lorebook.forEach((l, idx) => {
      if (l.mode === 'folder') return;
      list.push({
        id: `lore-${l.id || idx}`,
        title: l.comment || '(제목 없는 로어북)',
        subtitle: l.keys ? `로어북 / ${l.keys}` : `로어북 / ${l.file_path}`,
        section: 'lorebook',
        file: l.file_path,
      });
    });
    doc.prompts.forEach((p, idx) => {
      list.push({
        id: `prompt-${p.id || idx}`,
        title: p.name || p.type,
        subtitle: `프롬프트 블록 / ${p.type}`,
        section: 'prompts',
        file: p.file_path,
      });
    });
    doc.lua_triggers.forEach((s, idx) => {
      list.push({
        id: `lua-${s.id || idx}`,
        title: s.name || '(이름 없는 Lua)',
        subtitle: `Lua · ${s.event}${s.low_level_access ? ' · LLA' : ''}`,
        section: 'scripts',
        file: s.file_path,
      });
    });
    doc.regex_scripts.forEach((r, idx) => {
      list.push({
        id: `rx-${r.id || idx}`,
        title: r.comment || '(이름 없는 정규식)',
        subtitle: `정규식 / ${r.type}`,
        section: 'scripts',
        file: r.file_path,
      });
    });
    if (doc.kind === 'risup') {
      list.push({
        id: 'sec-toggles',
        title: '토글 및 변수',
        subtitle: 'toggles.txt / variables.txt',
        section: 'toggles',
        file: 'toggles.txt',
      });
    } else {
      list.push({
        id: 'sec-toggles',
        title: '커스텀 토글',
        subtitle: 'toggles.txt',
        section: 'toggles',
        file: 'toggles.txt',
      });
      list.push({
        id: 'sec-styles',
        title: '배경 및 스타일',
        subtitle: 'styles/background.html',
        section: 'styles',
      });
      list.push({
        id: 'sec-assets',
        title: `에셋 (${doc.assets.length})`,
        subtitle: '이미지 및 미디어 에셋 관리',
        section: 'assets',
      });
    }
    return list;
  }, [doc]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return entries.slice(0, 30);
    return entries
      .filter((e) => e.title.toLowerCase().includes(q) || e.subtitle.toLowerCase().includes(q))
      .slice(0, 30);
  }, [entries, query]);

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setCursor((c) => Math.min(c + 1, Math.max(filtered.length - 1, 0)));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setCursor((c) => Math.max(c - 1, 0));
    } else if (e.key === 'Enter' && filtered[cursor]) {
      e.preventDefault();
      onSelect(filtered[cursor]);
      onClose();
    }
  };

  return (
    <div
      className="palette-backdrop"
      onPointerDown={(e) => {
        backdropDownRef.current = e.target === e.currentTarget;
      }}
      onClick={(e) => {
        if (backdropDownRef.current && e.target === e.currentTarget) {
          onClose();
        }
        backdropDownRef.current = false;
      }}
    >
      <dialog
        open
        aria-modal="true"
        aria-label="빠른 항목 이동"
        className="palette-panel"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={handleKeyDown}
      >
        <div className="palette-input-wrap">
          <Search size={17} style={{ color: 'var(--ink-muted)', flexShrink: 0 }} />
          <input
            ref={inputRef}
            aria-label="빠른 이동 검색"
            className="palette-input"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setCursor(0);
            }}
            placeholder="로어북, 프롬프트 블록, 인사말, 정규식 검색..."
          />
          <button
            type="button"
            className="btn-subtle btn-compact"
            onClick={() => {
              onOpenDiagnostics();
              onClose();
            }}
          >
            진단실 열기
          </button>
        </div>

        <div className="palette-list">
          {filtered.length === 0 ? (
            <div className="empty-state" style={{ padding: 28 }}>
              일치하는 항목이 없습니다.
            </div>
          ) : (
            filtered.map((entry, idx) => (
              <button
                key={entry.id}
                type="button"
                className={`list-item${idx === cursor ? ' selected' : ''}`}
                onClick={() => {
                  onSelect(entry);
                  onClose();
                }}
              >
                <div className="list-item-main">
                  <span className="list-item-title">{entry.title}</span>
                  <span className="list-item-sub">{entry.subtitle}</span>
                </div>
              </button>
            ))
          )}
        </div>

        <div className="palette-footer">
          <span>↑↓ 이동 · Enter 열기 · Esc 닫기</span>
          <span>{filtered.length}개 항목</span>
        </div>
      </dialog>
    </div>
  );
}
