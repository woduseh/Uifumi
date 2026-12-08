import { useCallback, useEffect, useRef, useState } from 'react';
import {
  buildPreviewBodyHtml,
  buildPreviewSrcDoc,
  buildPreviewStyles,
} from '../lib/preview-render';
import type { ThemeMode } from '../lib/types';

interface PreviewFrameProps {
  title: string;
  html: string;
  rawCss: string;
  theme: ThemeMode;
  layout: 'desktop' | 'mobile' | 'dock';
}

interface FrameState {
  html: string;
  rawCss: string;
  theme: ThemeMode;
  layout: 'desktop' | 'mobile' | 'dock';
}

export function PreviewFrame({ title, html, rawCss, theme, layout }: PreviewFrameProps) {
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const loadedRef = useRef(false);
  const latestRef = useRef<FrameState>({ html, rawCss, theme, layout });
  latestRef.current = { html, rawCss, theme, layout };

  const [initialSrcDoc] = useState(() => buildPreviewSrcDoc(html, rawCss, theme, layout));

  const linkGuardAttachedRef = useRef<Document | null>(null);

  const patchInPlace = useCallback((state: FrameState) => {
    const doc = iframeRef.current?.contentDocument;
    if (!doc) return;
    if (linkGuardAttachedRef.current !== doc) {
      linkGuardAttachedRef.current = doc;
      doc.addEventListener('click', (e) => {
        const target = e.target as Element | null;
        const anchor = target?.closest?.('a[href]');
        if (!anchor) return;
        const href = (anchor.getAttribute('href') ?? '').trim();
        if (!href.startsWith('#')) {
          e.preventDefault();
        }
      });
    }
    const styleEl = doc.getElementById('uifumi-preview-style');
    const canvas = doc.querySelector('.risu-preview-canvas');
    if (!styleEl || !canvas) return;

    doc.documentElement.dataset.theme = state.theme;
    const nextStyles = buildPreviewStyles(state.rawCss, state.theme, state.layout);
    if (styleEl.textContent !== nextStyles) {
      styleEl.textContent = nextStyles;
    }
    const nextBody = buildPreviewBodyHtml(state.html, state.theme);
    if (canvas.innerHTML !== nextBody) {
      canvas.innerHTML = nextBody;
    }
  }, []);

  useEffect(() => {
    if (!loadedRef.current) return;
    patchInPlace({ html, rawCss, theme, layout });
  }, [html, rawCss, theme, layout, patchInPlace]);

  return (
    <iframe
      ref={iframeRef}
      title={title}
      className="preview-iframe"
      sandbox="allow-same-origin"
      srcDoc={initialSrcDoc}
      onLoad={() => {
        loadedRef.current = true;
        patchInPlace(latestRef.current);
      }}
    />
  );
}
