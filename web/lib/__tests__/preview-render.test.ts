// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import {
  buildPreviewBodyHtml,
  buildPreviewSrcDoc,
  buildPreviewStyles,
  previewPaddingForLayout,
  renderPreviewHtml,
} from '../preview-render';
import type { AssetEntry } from '../types';

const ASSETS: AssetEntry[] = [
  {
    path: 'assets/other/hero_smile.webp',
    name: 'hero_smile',
    aliases: ['happy'],
    ext: 'webp',
    size_bytes: 1024,
    is_icon: false,
  },
  {
    path: 'assets/other/bg.night.png',
    name: 'bg.night',
    ext: 'png',
    size_bytes: 2048,
    is_icon: false,
  },
];

describe('preview-render', () => {
  it('substitutes raw, image, img, and asset macros consistently with diagnose.rs', () => {
    const src = [
      '{{raw::hero_smile}}',
      '{{img::hero_smile.webp}}',
      '{{image::embeded://assets/other/bg.night.png}}',
      '{{asset::bg.night}}',
      '{{asset::nonexistent_sprite}}',
    ].join('\n');

    const { html } = renderPreviewHtml(src, '', 'C:/work/bot', ASSETS);
    expect(html).toContain(
      '/api/asset?workspace=C%3A%2Fwork%2Fbot&amp;path=assets%2Fother%2Fhero_smile.webp',
    );
    expect(html).toContain(
      '/api/asset?workspace=C%3A%2Fwork%2Fbot&amp;path=assets%2Fother%2Fbg.night.png',
    );
    expect(html.match(/<img\b/g)?.length).toBe(4);
    expect(html).not.toContain('nonexistent_sprite');
  });

  it('resolves a card alias independently of the image filename', () => {
    const { html } = renderPreviewHtml('{{img::happy}} {{img::happy.webp}}', '', 'C:/bot', ASSETS);
    expect(html.match(/hero_smile\.webp/g)).toHaveLength(2);
  });

  it('extracts style blocks, rewrites img tags, and strips scripts via DOMPurify', () => {
    const bg = '<style>.box { color: red; }</style><div class="frame"><img src="hero_smile"></div>';
    const text =
      '<style>.title { font-weight: 700; }</style><script>alert(1)</script><p class="title">Hello</p>';

    const { html, rawCss } = renderPreviewHtml(text, bg, 'C:/work/bot', ASSETS);
    expect(rawCss).toContain('.box { color: red; }');
    expect(rawCss).toContain('.title { font-weight: 700; }');
    expect(html).not.toContain('<script');
    expect(html).toContain('risu-bg-layer');
    expect(html).toContain('hero_smile.webp');
  });

  it('escapes closing style tags and builds complete preview document', () => {
    const css = buildPreviewStyles('body { content: "</style><script>"; }', 'dark', 'mobile');
    expect(css).toContain('<\\/style');
    expect(css).toContain(previewPaddingForLayout('mobile'));

    expect(buildPreviewBodyHtml('', 'light')).toContain('표시할 본문이 없습니다.');
    const srcDoc = buildPreviewSrcDoc('<p>Hi</p>', '', 'dark', 'desktop');
    expect(srcDoc).toContain('data-theme="dark"');
    expect(srcDoc).toContain('<p>Hi</p>');
  });

  it('substitutes asset macros in background HTML and CSS, and preserves fenced code style blocks', () => {
    const bg =
      '<style>.bg { background: url({{raw::bg.night}}); }</style><div class="hero">{{raw::hero_smile}}</div>';
    const text = '```html\n<style>.code-example { color: green; }</style>\n```\nHello';

    const { html, rawCss } = renderPreviewHtml(text, bg, 'C:/work/bot', ASSETS);
    expect(rawCss).toContain(
      '/api/asset?workspace=C%3A%2Fwork%2Fbot&path=assets%2Fother%2Fbg.night.png',
    );
    expect(rawCss).not.toContain('.code-example');
    expect(html).toContain('hero_smile.webp');
    expect(html).toContain('&lt;style&gt;.code-example');
  });

  it('allows asset:// URIs through DOMPurify', () => {
    const { html } = renderPreviewHtml(
      '<img src="asset://localhost/hero.webp" alt="hero" />',
      '',
      'C:/work/bot',
      ASSETS,
    );
    expect(html).toContain('src="asset://localhost/hero.webp"');
  });

  it('substitutes bg, emotion, path, and source asset macros in CSS and markup', () => {
    const bg = '<style>.stage { background-image: url({{bg::bg.night}}); }</style>';
    const text = '{{emotion::hero_smile}} <img src="{{path::bg.night}}" /> {{source::hero_smile}}';
    const { html, rawCss } = renderPreviewHtml(text, bg, 'C:/work/bot', ASSETS);
    expect(rawCss).toContain('bg.night.png');
    expect(html).toContain('hero_smile.webp');
    expect(html).toContain('bg.night.png');
    expect(html.match(/<img\b/g)?.length).toBe(2);
  });
});
