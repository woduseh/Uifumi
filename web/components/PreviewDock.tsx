import { X } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import { renderPreviewHtml } from '../lib/preview-render';
import type { SimulateResult, WorkspaceDocument } from '../lib/types';

interface PreviewDockProps {
  doc: WorkspaceDocument;
  onClose: () => void;
}

export function PreviewDock({ doc, onClose }: PreviewDockProps) {
  const [viewport, setViewport] = useState<'desktop' | 'mobile'>('desktop');
  const [greetingChoice, setGreetingChoice] = useState<number>(-1);
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);

  const previewSource = useMemo(() => {
    if (greetingChoice >= 0 && doc.greetings[greetingChoice]) {
      return doc.greetings[greetingChoice].content;
    }
    return doc.first_message || doc.description;
  }, [doc, greetingChoice]);

  useEffect(() => {
    let cancelled = false;
    simulateWorkspace(doc.workspace_dir, {
      message: '',
      mode: 'editdisplay',
      input_text: previewSource,
    })
      .then((res) => {
        if (!cancelled) setSimResult(res);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [doc.workspace_dir, previewSource]);

  const rendered = useMemo(() => {
    const text = simResult ? simResult.after_regex : previewSource;
    return renderPreviewHtml(text, doc.background_html, doc.workspace_dir, doc.assets);
  }, [simResult, previewSource, doc.background_html, doc.workspace_dir, doc.assets]);

  return (
    <aside className="right-dock" aria-label="실시간 미리보기">
      <div className="dock-header">
        <span style={{ fontSize: 'var(--text-sm)', fontWeight: 600 }}>실시간 미리보기</span>
        <button type="button" className="icon-mini" aria-label="미리보기 닫기" onClick={onClose}>
          <X size={16} />
        </button>
      </div>

      <div className="dock-body">
        <div className="master-toolbar-row" style={{ justifyContent: 'space-between' }}>
          <select
            aria-label="미리볼 인사말"
            className="select-input"
            style={{ maxWidth: 210 }}
            value={greetingChoice}
            onChange={(e) => setGreetingChoice(Number(e.target.value))}
          >
            <option value={-1}>첫 메시지</option>
            {doc.greetings.map((_, idx) => (
              <option key={idx} value={idx}>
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
          {rendered.scopedCss && <style>{rendered.scopedCss}</style>}
          <div
            className="preview-prose"
            // biome-ignore lint/security/noDangerouslySetInnerHtml: sanitized via DOMPurify
            dangerouslySetInnerHTML={{
              __html:
                rendered.html || '<p style="color: var(--ink-muted)">표시할 본문이 없습니다.</p>',
            }}
          />
        </div>
      </div>
    </aside>
  );
}
