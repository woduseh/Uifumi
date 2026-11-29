import { Maximize2, X } from 'lucide-react';
import { useState } from 'react';
import { usePreviewSimulation } from '../hooks/usePreviewSimulation';
import type { ThemeMode, WorkspaceDocument } from '../lib/types';
import { PreviewFrame } from './PreviewFrame';

interface PreviewDockProps {
  doc: WorkspaceDocument;
  theme: ThemeMode;
  greetingIndex: number;
  onChangeGreetingIndex: (idx: number) => void;
  onExpandFullscreen: () => void;
  onClose: () => void;
}

export function PreviewDock({
  doc,
  theme,
  greetingIndex,
  onChangeGreetingIndex,
  onExpandFullscreen,
  onClose,
}: PreviewDockProps) {
  const [viewport, setViewport] = useState<'desktop' | 'mobile'>('desktop');
  const { safeIndex, rendered } = usePreviewSimulation({ doc, greetingIndex });

  return (
    <aside className="right-dock" aria-label="실시간 미리보기 독">
      <div className="dock-header">
        <span style={{ fontSize: 'var(--text-sm)', fontWeight: 600 }}>실시간 미리보기</span>
        <div className="header-right" style={{ gap: 4 }}>
          <button
            type="button"
            className="btn-ghost"
            style={{ height: 28, padding: '0 8px' }}
            onClick={onExpandFullscreen}
            title="데스크톱 전체화면으로 크게 보기"
          >
            <Maximize2 size={14} />
            <span>크게 보기</span>
          </button>
          <button type="button" className="icon-mini" aria-label="미리보기 닫기" onClick={onClose}>
            <X size={16} />
          </button>
        </div>
      </div>

      <div className="dock-body">
        <div className="master-toolbar-row" style={{ justifyContent: 'space-between' }}>
          <select
            aria-label="미리볼 인사말"
            className="select-input"
            style={{ maxWidth: 210 }}
            value={safeIndex}
            onChange={(e) => onChangeGreetingIndex(Number(e.target.value))}
          >
            <option value={-1}>첫 메시지</option>
            {doc.greetings.map((g, idx) => (
              <option key={g.id || g.file_path || `greet-${idx}`} value={idx}>
                대체 인사말 {idx + 1}
              </option>
            ))}
          </select>

          <div className="segmented" role="tablist" aria-label="미리보기 화면 폭">
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewport === 'desktop'}
              onClick={() => setViewport('desktop')}
            >
              넓게
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewport === 'mobile'}
              onClick={() => setViewport('mobile')}
            >
              모바일
            </button>
          </div>
        </div>

        <div className={`preview-stage${viewport === 'mobile' ? ' mobile-width' : ''}`}>
          <PreviewFrame
            title="실시간 미리보기 독"
            html={rendered.html}
            rawCss={rendered.rawCss}
            theme={theme}
            layout={viewport === 'mobile' ? 'mobile' : 'dock'}
          />
        </div>
      </div>
    </aside>
  );
}
