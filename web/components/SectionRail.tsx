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
        count: doc.lua_sections.length + doc.regex_scripts.length,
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
      count: doc.lua_sections.length + doc.regex_scripts.length,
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
      <div className="mobile-section-bar">
        <select
          aria-label="편집 섹션 선택"
          className="select-input"
          value={active}
          onChange={(e) => onSelect(e.target.value as StudioSection)}
        >
          {items.map((item) => (
            <option key={item.id} value={item.id}>
              {item.label}
              {item.count !== undefined ? ` (${item.count})` : ''}
            </option>
          ))}
        </select>
      </div>

      <nav className="section-rail" aria-label="문서 섹션">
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
    </>
  );
}
