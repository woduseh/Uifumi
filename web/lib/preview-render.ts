import DOMPurify from 'dompurify';
import { marked } from 'marked';
import { assetUrl } from './api';
import type { AssetEntry, ThemeMode } from './types';

const PURIFY_CONFIG = {
  ALLOWED_URI_REGEXP:
    /^(?:(?:(?:f|ht)tps?|mailto|tel|callto|sms|cid|xmpp|asset):|[^a-z]|[a-z+.-]+(?:[^a-z+.-:]|$))/i,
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
};

function escapeHtmlAttr(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/"/g, '&quot;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

function stripLastExtension(name: string): string {
  const slash = Math.max(name.lastIndexOf('/'), name.lastIndexOf('\\'));
  const dot = name.lastIndexOf('.');
  return dot > slash ? name.slice(0, dot) : name;
}

function resolveAssetLookup(workspaceDir: string, assets: AssetEntry[]): Map<string, string> {
  const map = new Map<string, string>();
  for (const a of assets) {
    const url = assetUrl(workspaceDir, a.path);
    map.set(a.path, url);
    map.set(`embeded://${a.path}`, url);
    map.set(a.name, url);
    for (const alias of a.aliases ?? []) {
      map.set(alias, url);
      if (a.ext) map.set(`${alias}.${a.ext}`, url);
    }
    const filename = a.path.split('/').pop();
    if (filename) {
      map.set(filename, url);
      const stem = stripLastExtension(filename);
      if (stem && !map.has(stem)) map.set(stem, url);
    }
  }
  return map;
}

function lookupAsset(lookup: Map<string, string>, rawSrc: string): string | undefined {
  const key = rawSrc.trim();
  if (!key) return undefined;
  const direct = lookup.get(key);
  if (direct) return direct;
  const stem = stripLastExtension(key);
  return stem !== key ? lookup.get(stem) : undefined;
}

function extractStyles(source: string): { stripped: string; css: string } {
  let css = '';
  const styleRe = /<style[^>]*>([\s\S]*?)<\/style>/gi;
  // Preserve <style> blocks that appear inside Markdown fenced code blocks (``` or ~~~).
  const fenceRe =
    /(^|\n)([ \t]{0,3}(?:`{3,}|~{3,})[^\n]*\n[\s\S]*?\n[ \t]{0,3}(?:`{3,}|~{3,})[ \t]*(?=\n|$))/g;
  const segments: string[] = [];
  let lastIdx = 0;
  for (const m of source.matchAll(fenceRe)) {
    const start = m.index ?? 0;
    const before = source.slice(lastIdx, start);
    segments.push(
      before.replace(styleRe, (_full, body: string) => {
        css += `${body}\n`;
        return '';
      }),
    );
    segments.push(m[0]);
    lastIdx = start + m[0].length;
  }
  const tail = source.slice(lastIdx);
  segments.push(
    tail.replace(styleRe, (_full, body: string) => {
      css += `${body}\n`;
      return '';
    }),
  );
  return { stripped: segments.join(''), css };
}

function replaceAssetMacrosInCss(rawCss: string, lookup: Map<string, string>): string {
  return rawCss.replace(
    /\{\{(?:raw|image|img|asset|bg|emotion|path|source)::([^}]+)\}\}/gi,
    (full, rawName: string) => {
      const found = lookupAsset(lookup, rawName);
      return found ?? full;
    },
  );
}

function replaceAssetMacrosInMarkup(source: string, lookup: Map<string, string>): string {
  // Inside HTML attribute quotes or CSS url(...), substitute the resolved URL directly.
  const attrReplaced = source.replace(
    /((?:src|href|poster)\s*=\s*["']|url\(\s*["']?)\{\{(?:raw|image|img|asset|bg|emotion|path|source)::([^}]+)\}\}/gi,
    (full, prefix: string, rawName: string) => {
      const found = lookupAsset(lookup, rawName);
      return found ? `${prefix}${escapeHtmlAttr(found)}` : full;
    },
  );
  const pathReplaced = attrReplaced.replace(
    /\{\{(?:path|source)::([^}]+)\}\}/gi,
    (_m, rawName: string) => {
      const found = lookupAsset(lookup, rawName);
      return found ? escapeHtmlAttr(found) : '';
    },
  );
  return pathReplaced.replace(
    /\{\{(?:raw|image|img|asset|bg|emotion)::([^}]+)\}\}/gi,
    (_m, rawName: string) => {
      const key = rawName.trim();
      const found = lookupAsset(lookup, key);
      return found ? `<img src="${escapeHtmlAttr(found)}" alt="${escapeHtmlAttr(key)}" />` : '';
    },
  );
}

function rewriteImagesBeforeSanitize(rawHtml: string, lookup: Map<string, string>): string {
  if (typeof DOMParser === 'undefined' || !rawHtml.toLowerCase().includes('<img')) {
    return rawHtml;
  }
  const parsed = new DOMParser().parseFromString(rawHtml, 'text/html');
  for (const img of parsed.body.querySelectorAll('img[src]')) {
    const src = img.getAttribute('src');
    if (!src) continue;
    const resolved = lookupAsset(lookup, src);
    if (resolved) img.setAttribute('src', resolved);
  }
  return parsed.body.innerHTML;
}

function sanitizeAndRewriteImages(rawHtml: string, lookup: Map<string, string>): string {
  const rewritten = rewriteImagesBeforeSanitize(rawHtml, lookup);
  return DOMPurify.sanitize(rewritten, PURIFY_CONFIG);
}

function readPreviewPalette(theme: ThemeMode): { bg: string; fg: string; muted: string } {
  const fallback =
    theme === 'dark'
      ? { bg: '#141821', fg: '#f1f4f9', muted: '#939db0' }
      : { bg: '#ffffff', fg: '#111827', muted: '#5b6475' };
  if (typeof window === 'undefined' || typeof document === 'undefined') return fallback;
  if (document.documentElement.dataset.theme !== theme) return fallback;
  const styles = getComputedStyle(document.documentElement);
  return {
    bg: styles.getPropertyValue('--bg-sheet').trim() || fallback.bg,
    fg: styles.getPropertyValue('--ink-primary').trim() || fallback.fg,
    muted: styles.getPropertyValue('--ink-muted').trim() || fallback.muted,
  };
}

export function previewPaddingForLayout(layout: 'desktop' | 'mobile' | 'dock'): string {
  if (layout === 'desktop') return '28px 36px 56px';
  if (layout === 'mobile') return '18px 16px 28px';
  return '16px 16px 28px';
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
  const rawCss = replaceAssetMacrosInCss(`${bgExtracted.css}\n${textExtracted.css}`.trim(), lookup);

  const replacedAssets = replaceAssetMacrosInMarkup(textExtracted.stripped, lookup);

  const rawHtml = marked.parse(replacedAssets, { async: false, breaks: true }) as string;
  const bodyHtml = sanitizeAndRewriteImages(rawHtml, lookup);
  const bgTrimmed = replaceAssetMacrosInMarkup(bgExtracted.stripped.trim(), lookup);
  const bgMarkup = bgTrimmed
    ? `<div class="risu-bg-layer">${sanitizeAndRewriteImages(bgTrimmed, lookup)}</div>`
    : '';

  return { html: `${bgMarkup}${bodyHtml}`, rawCss };
}

export function buildPreviewStyles(
  rawCss: string,
  theme: ThemeMode,
  layout: 'desktop' | 'mobile' | 'dock',
): string {
  const { bg, fg } = readPreviewPalette(theme);
  const padding = previewPaddingForLayout(layout);
  const safeCss = rawCss.replace(/<\/style/gi, '<\\/style');
  return `*, *::before, *::after { box-sizing: border-box; }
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
${safeCss}`;
}

export function buildPreviewBodyHtml(html: string, theme: ThemeMode): string {
  const { muted } = readPreviewPalette(theme);
  return html || `<p style="color:${muted}">표시할 본문이 없습니다.</p>`;
}

export function buildPreviewSrcDoc(
  html: string,
  rawCss: string,
  theme: ThemeMode,
  layout: 'desktop' | 'mobile' | 'dock',
): string {
  const styles = buildPreviewStyles(rawCss, theme, layout);
  const body = buildPreviewBodyHtml(html, theme);
  return `<!doctype html>
<html lang="ko" data-theme="${theme}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<style id="uifumi-preview-style">
${styles}
</style>
</head>
<body>
<div class="risu-preview-canvas">${body}</div>
</body>
</html>`;
}
