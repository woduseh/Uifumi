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

function scopePreviewCss(rawCss: string): string {
  if (!rawCss.trim()) return '';
  return rawCss.replace(
    /(^|[},;\s])(?:html|body|:root)(?=[\s,{:.#\[>~+])/gi,
    '$1.risu-preview-canvas',
  );
}

export function renderPreviewHtml(
  text: string,
  backgroundHtml: string,
  workspaceDir: string,
  assets: AssetEntry[],
): { html: string; scopedCss: string } {
  const lookup = resolveAssetLookup(workspaceDir, assets);

  const bgExtracted = extractStyles(backgroundHtml);
  const textExtracted = extractStyles(text);
  const scopedCss = scopePreviewCss(`${bgExtracted.css}\n${textExtracted.css}`);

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

  return { html: sanitized, scopedCss };
}
