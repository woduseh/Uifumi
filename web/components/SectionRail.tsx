import {
  BookOpen,
  Code2,
  FileText,
  Image as ImageIcon,
  Layers,
  MessageSquare,
  Palette,
  Sliders,
} from 'lucide-react';
import type { ReactNode } from 'react';
import type { StudioSection, WorkspaceDocument } from '../lib/types';

interface SectionDef {
  id: StudioSection;
  label: string;
  count?: number;
  icon: ReactNode;
}

export function sectionsForDocument(doc: WorkspaceDocument): SectionDef[] {
  if (doc.kind === 'risup') {
    return [
      { id: 'overview', label: '개요 및 파라미터', icon: <FileText size={16} /> },
      {
        id: 'prompts',
        label: '프롬프트 블록',
        count: doc.prompts.length,
        icon: <Layers size={16} />,
      },
      { id: 'toggles', label: '토글 및 변수', icon: <Sliders size={16} /> },
      {
        id: 'scripts',
        label: '정규식',
        count: doc.regex_scripts.length,
        icon: <Code2 size={16} />,
      },
    ];
  }

  if (doc.kind === 'risum') {
    return [
      { id: 'overview', label: '모듈 개요', icon: <FileText size={16} /> },
      {
        id: 'lorebook',
        label: '로어북',
        count: doc.lorebook.filter((l) => l.mode !== 'folder').length,
        icon: <BookOpen size={16} />,
      },
      {
        id: 'scripts',
        label: '스크립트',
        count: doc.lua_triggers.length + doc.regex_scripts.length,
        icon: <Code2 size={16} />,
      },
      { id: 'styles', label: '배경 및 스타일', icon: <Palette size={16} /> },
      {
        id: 'assets',
        label: '에셋',
        count: doc.assets.length,
        icon: <ImageIcon size={16} />,
      },
    ];
  }

  return [
    { id: 'overview', label: '개요', icon: <FileText size={16} /> },
    {
      id: 'greetings',
      label: '인사말',
      count: 1 + doc.greetings.length,
      icon: <MessageSquare size={16} />,
    },
    {
      id: 'lorebook',
      label: '로어북',
      count: doc.lorebook.filter((l) => l.mode !== 'folder').length,
      icon: <BookOpen size={16} />,
    },
    {
      id: 'scripts',
      label: '스크립트',
      count: doc.lua_triggers.length + doc.regex_scripts.length,
      icon: <Code2 size={16} />,
    },
    { id: 'styles', label: '스타일', icon: <Palette size={16} /> },
    {
      id: 'assets',
      label: '에셋',
      count: doc.assets.length,
      icon: <ImageIcon size={16} />,
    },
  ];
}

interface SectionRailProps {
  doc: WorkspaceDocument;
  active: StudioSection;
  onSelect: (sec: StudioSection) => void;
}

export function SectionRail({ doc, active, onSelect }: SectionRailProps) {
  const items = sectionsForDocument(doc);
  return (
    <>
      <nav className="mobile-section-bar" aria-label="편집 섹션 선택">
        <div className="mobile-section-pills">
          {items.map((item) => (
            <button
              key={item.id}
              type="button"
              className="mobile-section-pill"
              aria-current={active === item.id ? 'page' : undefined}
              onClick={() => onSelect(item.id)}
            >
              {item.icon}
              <span>{item.label}</span>
              {item.count !== undefined && <span className="rail-count">{item.count}</span>}
            </button>
          ))}
        </div>
      </nav>

      <aside className="section-rail" aria-label="문서 섹션">
        <nav className="section-rail-nav">
          {items.map((item) => (
            <button
              key={item.id}
              type="button"
              className="rail-btn"
              aria-current={active === item.id ? 'page' : undefined}
              onClick={() => onSelect(item.id)}
            >
              <span className="rail-btn-left">
                {item.icon}
                <span>{item.label}</span>
              </span>
              {item.count !== undefined && <span className="rail-count">{item.count}</span>}
            </button>
          ))}
        </nav>

        <div className="rail-footer">
          <span>항목 빠르게 찾기</span>
          <kbd className="kbd-hint">Ctrl K</kbd>
        </div>
      </aside>
    </>
  );
}
