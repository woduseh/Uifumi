import { ArrowLeft, Monitor, PanelRight, PenSquare, Smartphone } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import { renderPreviewHtml } from '../lib/preview-render';
import type { SimulateResult, WorkspaceDocument } from '../lib/types';

interface PreviewWorkspaceProps {
  doc: WorkspaceDocument;
  theme: 'light' | 'dark';
  greetingIndex: number;
  onChangeGreetingIndex: (idx: number) => void;
  onEditGreeting: (idx: number) => void;
  onSwitchToDock: () => void;
  onClose: () => void;
}

function buildMobileFrameSrcDoc(html: string, scopedCss: string, theme: 'light' | 'dark'): string {
  const isDark = theme === 'dark';
  const bg = isDark ? '#20232d' : '#faf8f4';
  const fg = isDark ? '#ebe7df' : '#1e222d';
  const muted = isDark ? '#aaa6a0' : '#585960';
  const body = html || `<p style="color:${muted}">표시할 본문이 없습니다.</p>`;
  return `<!doctype html>
<html lang="ko" data-theme="${theme}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<style>
*, *::before, *::after { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  background: ${bg};
  color: ${fg};
  font-family: "Pretendard Variable", "Pretendard", "SUIT Variable", "Segoe UI Variable Text", "Malgun Gothic", system-ui, sans-serif;
  font-size: 15px;
  line-height: 1.7;
  word-break: keep-all;
  overflow-wrap: anywhere;
  -webkit-font-smoothing: antialiased;
}
.risu-preview-canvas {
  width: 100%;
  padding: 18px 16px 28px;
}
.risu-preview-canvas img {
  max-width: 100%;
  height: auto;
  border-radius: 4px;
}
${scopedCss}
</style>
</head>
<body>
<div class="risu-preview-canvas">${body}</div>
</body>
</html>`;
}

export function PreviewWorkspace({
  doc,
  theme,
  greetingIndex,
  onChangeGreetingIndex,
  onEditGreeting,
  onSwitchToDock,
  onClose,
}: PreviewWorkspaceProps) {
  const [viewport, setViewport] = useState<'desktop' | 'mobile'>('desktop');
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);

  const safeIndex = greetingIndex >= 0 && greetingIndex < doc.greetings.length ? greetingIndex : -1;

  const previewSource = useMemo(() => {
    if (safeIndex >= 0 && doc.greetings[safeIndex]) {
      return doc.greetings[safeIndex].content;
    }
    return doc.first_message || doc.description;
  }, [doc, safeIndex]);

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

  const mobileSrcDoc = useMemo(
    () => buildMobileFrameSrcDoc(rendered.html, rendered.scopedCss, theme),
    [rendered.html, rendered.scopedCss, theme],
  );

  return (
    <section className="preview-workspace" aria-label="첫 메시지 전체화면 미리보기">
      <div className="preview-topbar">
        <div className="preview-topbar-group">
          <button type="button" className="btn-ghost" onClick={onClose}>
            <ArrowLeft size={15} />
            <span>편집으로</span>
          </button>
          <span className="header-divider" aria-hidden="true" />
          <select
            aria-label="미리볼 인사말"
            className="select-input preview-greeting-select"
            value={safeIndex}
            onChange={(e) => onChangeGreetingIndex(Number(e.target.value))}
          >
            <option value={-1}>첫 메시지 (기본)</option>
            {doc.greetings.map((g, idx) => (
              <option key={`${g.file_path}-${idx}`} value={idx}>
                대체 인사말 {idx + 1}
              </option>
            ))}
          </select>
          {doc.kind === 'charx' && (
            <button type="button" className="btn-subtle" onClick={() => onEditGreeting(safeIndex)}>
              <PenSquare size={14} />
              <span>이 인사말 편집</span>
            </button>
          )}
        </div>

        <div className="preview-topbar-group">
          <div className="segmented" role="tablist" aria-label="미리보기 화면 폭">
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewport === 'desktop'}
              onClick={() => setViewport('desktop')}
            >
              <Monitor size={13} style={{ marginRight: 5, verticalAlign: '-2px' }} />
              데스크톱 전체폭
            </button>
            <button
              type="button"
              role="tab"
              className="segmented-item"
              aria-selected={viewport === 'mobile'}
              onClick={() => setViewport('mobile')}
            >
              <Smartphone size={13} style={{ marginRight: 5, verticalAlign: '-2px' }} />
              모바일 390px
            </button>
          </div>
          <button
            type="button"
            className="btn-subtle hide-narrow"
            onClick={onSwitchToDock}
            title="편집 화면 우측 독으로 전환"
          >
            <PanelRight size={14} />
            <span>우측 독으로 보기</span>
          </button>
        </div>
      </div>

      <div className={`preview-workspace-body ${viewport}`}>
        <div className={`preview-full-frame ${viewport}`}>
          {viewport === 'mobile' ? (
            <>
              <div className="preview-frame-caption">
                <span>모바일 화면 기준 (390px)</span>
                <span>{safeIndex >= 0 ? `대체 인사말 ${safeIndex + 1}` : '첫 메시지'}</span>
              </div>
              <iframe
                title="모바일 첫 메시지 미리보기"
                className="preview-mobile-iframe"
                sandbox="allow-same-origin"
                srcDoc={mobileSrcDoc}
              />
            </>
          ) : (
            <div className="risu-preview-canvas preview-prose">
              {rendered.scopedCss && <style>{rendered.scopedCss}</style>}
              <div
                // biome-ignore lint/security/noDangerouslySetInnerHtml: sanitized via DOMPurify
                dangerouslySetInnerHTML={{
                  __html:
                    rendered.html ||
                    '<p style="color: var(--ink-muted)">표시할 본문이 없습니다.</p>',
                }}
              />
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
