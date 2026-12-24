import {
  BookOpen,
  ClipboardList,
  Code2,
  FileText,
  Image as ImageIcon,
  Layers,
  MessageSquare,
  Palette,
  Sliders,
} from 'lucide-react';
import { type ReactNode, memo, useMemo } from 'react';
import type { ArtifactKind, StudioSection } from '../lib/types';

interface SectionDef {
  id: StudioSection;
  label: string;
  count?: number;
  icon: ReactNode;
}

export interface SectionCounts {
  greetings: number;
  onboarding?: number;
  lorebook: number;
  scripts: number;
  regex: number;
  assets: number;
  prompts: number;
}

export function sectionsForKind(kind: ArtifactKind, counts: SectionCounts): SectionDef[] {
  if (kind === 'risup') {
    return [
      { id: 'overview', label: '개요 및 파라미터', icon: <FileText size={16} /> },
      {
        id: 'prompts',
        label: '프롬프트 블록',
        count: counts.prompts,
        icon: <Layers size={16} />,
      },
      { id: 'toggles', label: '토글 및 변수', icon: <Sliders size={16} /> },
      {
        id: 'scripts',
        label: '정규식',
        count: counts.regex,
        icon: <Code2 size={16} />,
      },
    ];
  }

  if (kind === 'risum') {
    return [
      { id: 'overview', label: '모듈 개요', icon: <FileText size={16} /> },
      {
        id: 'lorebook',
        label: '로어북',
        count: counts.lorebook,
        icon: <BookOpen size={16} />,
      },
      {
        id: 'scripts',
        label: '스크립트',
        count: counts.scripts,
        icon: <Code2 size={16} />,
      },
      { id: 'toggles', label: '커스텀 토글', icon: <Sliders size={16} /> },
      { id: 'styles', label: '배경 및 스타일', icon: <Palette size={16} /> },
      {
        id: 'assets',
        label: '에셋',
        count: counts.assets,
        icon: <ImageIcon size={16} />,
      },
    ];
  }

  return [
    { id: 'overview', label: '개요', icon: <FileText size={16} /> },
    {
      id: 'greetings',
      label: '인사말',
      count: 1 + counts.greetings,
      icon: <MessageSquare size={16} />,
    },
    {
      id: 'onboarding',
      label: '온보딩',
      count: counts.onboarding,
      icon: <ClipboardList size={16} />,
    },
    {
      id: 'lorebook',
      label: '로어북',
      count: counts.lorebook,
      icon: <BookOpen size={16} />,
    },
    {
      id: 'scripts',
      label: '스크립트',
      count: counts.scripts,
      icon: <Code2 size={16} />,
    },
    { id: 'toggles', label: '커스텀 토글', icon: <Sliders size={16} /> },
    { id: 'styles', label: '스타일', icon: <Palette size={16} /> },
    {
      id: 'assets',
      label: '에셋',
      count: counts.assets,
      icon: <ImageIcon size={16} />,
    },
  ];
}

interface SectionRailProps {
  kind: ArtifactKind;
  greetingsCount: number;
  onboardingCount?: number;
  lorebookCount: number;
  scriptsCount: number;
  regexCount: number;
  assetsCount: number;
  promptsCount: number;
  active: StudioSection;
  onSelect: (sec: StudioSection) => void;
}

export const SectionRail = memo(function SectionRail({
  kind,
  greetingsCount,
  onboardingCount,
  lorebookCount,
  scriptsCount,
  regexCount,
  assetsCount,
  promptsCount,
  active,
  onSelect,
}: SectionRailProps) {
  const items = useMemo(
    () =>
      sectionsForKind(kind, {
        greetings: greetingsCount,
        onboarding: onboardingCount,
        lorebook: lorebookCount,
        scripts: scriptsCount,
        regex: regexCount,
        assets: assetsCount,
        prompts: promptsCount,
      }),
    [
      kind,
      greetingsCount,
      onboardingCount,
      lorebookCount,
      scriptsCount,
      regexCount,
      assetsCount,
      promptsCount,
    ],
  );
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
});
