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

export function renderPreviewHtml(
  text: string,
  backgroundHtml: string,
  workspaceDir: string,
  assets: AssetEntry[],
): { html: string; scopedCss: string } {
  const lookup = resolveAssetLookup(workspaceDir, assets);

  const replacedAssets = text.replace(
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

  let scopedCss = '';
  const styleRe = /<style[^>]*>([\s\S]*?)<\/style>/gi;
  let match: RegExpExecArray | null = styleRe.exec(backgroundHtml);
  while (match !== null) {
    scopedCss += `${match[1]}\n`;
    match = styleRe.exec(backgroundHtml);
  }

  const sanitized = DOMPurify.sanitize(rewrittenImg, {
    ADD_ATTR: ['style', 'class'],
  });

  return { html: sanitized, scopedCss };
}
