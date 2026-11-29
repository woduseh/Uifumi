import DOMPurify from 'dompurify';
import { marked } from 'marked';
import { assetUrl } from './api';
import type { AssetEntry } from './types';

function resolveAssetLookup(workspaceDir: string, assets: AssetEntry[]): Map<string, string> {
  const map = new Map<string, string>();
  for (const a of assets) {
    const url = assetUrl(workspaceDir, a.path);
    map.set(a.path, url);
    map.set(`embeded://${a.path}`, url);
    map.set(a.name, url);
    const filename = a.path.split('/').pop();
    if (filename) map.set(filename, url);
  }
  return map;
}

function extractStyles(source: string): { stripped: string; css: string } {
  let css = '';
  const styleRe = /<style[^>]*>([\s\S]*?)<\/style>/gi;
  const stripped = source.replace(styleRe, (_full, body: string) => {
    css += `${body}\n`;
    return '';
  });
  return { stripped, css };
}

export function renderPreviewHtml(
  text: string,
  backgroundHtml: string,
  workspaceDir: string,
  assets: AssetEntry[],
): { html: string; rawCss: string } {
  const lookup = resolveAssetLookup(workspaceDir, assets);

  const bgExtracted = extractStyles(backgroundHtml);
  const textExtracted = extractStyles(text);
  const rawCss = `${bgExtracted.css}\n${textExtracted.css}`.trim();

  const replacedAssets = textExtracted.stripped.replace(
    /\{\{(?:raw|image|img)::([^}]+)\}\}/gi,
    (_m, rawName: string) => {
      const key = rawName.trim();
      const found = lookup.get(key);
      return found ? `<img src="${found}" alt="${key}" />` : '';
    },
  );

  const rawHtml = marked.parse(replacedAssets, { async: false, breaks: true }) as string;

  const rewrittenImg = rawHtml.replace(
    /<img([^>]+)src=["']([^"']+)["']/gi,
    (full, attrs: string, src: string) => {
      const key = src.trim();
      const found = lookup.get(key) ?? lookup.get(key.split('.')[0] ?? '');
      return found ? `<img${attrs}src="${found}"` : full;
    },
  );

  const sanitized = DOMPurify.sanitize(rewrittenImg, {
    ADD_TAGS: [
      'details',
      'summary',
      'input',
      'label',
      'svg',
      'path',
      'circle',
      'rect',
      'line',
      'polyline',
      'polygon',
      'g',
      'defs',
      'linearGradient',
      'stop',
    ],
    ADD_ATTR: [
      'style',
      'class',
      'id',
      'for',
      'type',
      'name',
      'checked',
      'open',
      'viewBox',
      'fill',
      'stroke',
      'stroke-width',
      'd',
      'aria-label',
      'aria-hidden',
    ],
  });

  return { html: sanitized, rawCss };
}

export function buildPreviewSrcDoc(
  html: string,
  rawCss: string,
  theme: 'light' | 'dark',
  layout: 'desktop' | 'mobile' | 'dock',
): string {
  const isDark = theme === 'dark';
  const bg = isDark ? '#20232d' : '#faf8f4';
  const fg = isDark ? '#ebe7df' : '#1e222d';
  const muted = isDark ? '#aaa6a0' : '#585960';
  const padding =
    layout === 'desktop'
      ? '28px 36px 56px'
      : layout === 'mobile'
        ? '18px 16px 28px'
        : '16px 16px 28px';
  const safeCss = rawCss.replace(/<\/style/gi, '<\\/style');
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
  padding: ${padding};
}
.risu-preview-canvas img {
  max-width: 100%;
  height: auto;
  border-radius: 4px;
}
${safeCss}
</style>
</head>
<body>
<div class="risu-preview-canvas">${body}</div>
</body>
</html>`;
}
