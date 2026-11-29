import {
  ArrowLeft,
  Monitor,
  PanelRight,
  PenSquare,
  Plus,
  RotateCcw,
  SlidersHorizontal,
  Smartphone,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { simulateWorkspace } from '../lib/api';
import { renderPreviewHtml } from '../lib/preview-render';
import { parseToggleLines } from '../lib/toggle-model';
import type { DiagnosisReport, SimulateResult, WorkspaceDocument } from '../lib/types';

interface PreviewWorkspaceProps {
  doc: WorkspaceDocument;
  diagnosis: DiagnosisReport | null;
  theme: 'light' | 'dark';
  greetingIndex: number;
  onChangeGreetingIndex: (idx: number) => void;
  onEditGreeting: (idx: number) => void;
  onSwitchToDock: () => void;
  onClose: () => void;
}

function parseDefaultVarsClient(raw: string): Record<string, string> {
  const map: Record<string, string> = {};
  for (const line of raw.split('\n')) {
    const t = line.trim();
    if (!t || t.startsWith('#')) continue;
    const eq = t.indexOf('=');
    if (eq > 0) {
      map[t.slice(0, eq).trim()] = t.slice(eq + 1).trim();
    }
  }
  return map;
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
  diagnosis,
  theme,
  greetingIndex,
  onChangeGreetingIndex,
  onEditGreeting,
  onSwitchToDock,
  onClose,
}: PreviewWorkspaceProps) {
  const [viewport, setViewport] = useState<'desktop' | 'mobile'>('desktop');
  const [labOpen, setLabOpen] = useState(false);
  const [userName, setUserName] = useState('User');
  const [varOverrides, setVarOverrides] = useState<Record<string, string>>({});
  const [toggleOverrides, setToggleOverrides] = useState<Record<string, string>>({});
  const [newVarName, setNewVarName] = useState('');
  const [simResult, setSimResult] = useState<SimulateResult | null>(null);

  const safeIndex = greetingIndex >= 0 && greetingIndex < doc.greetings.length ? greetingIndex : -1;

  const baseVars = useMemo(() => {
    const defaults = parseDefaultVarsClient(doc.variables);
    for (const key of Object.keys(diagnosis?.var_references ?? {})) {
      if (!(key in defaults)) defaults[key] = '';
    }
    return defaults;
  }, [doc.variables, diagnosis]);

  const toggleItems = useMemo(
    () =>
      parseToggleLines(doc.toggles).filter(
        (t): t is Extract<typeof t, { key: string }> => 'key' in t,
      ),
    [doc.toggles],
  );

  const mergedVars = useMemo(() => ({ ...baseVars, ...varOverrides }), [baseVars, varOverrides]);

  const mergedToggles = useMemo(() => {
    const out: Record<string, string> = {};
    for (const item of toggleItems) {
      out[item.key] = item.type === 'text' || item.type === 'textarea' ? '' : '0';
    }
    return { ...out, ...toggleOverrides };
  }, [toggleItems, toggleOverrides]);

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
      user_name: userName.trim() || 'User',
      variables: mergedVars,
      toggles: mergedToggles,
      input_text: previewSource,
    })
      .then((res) => {
        if (!cancelled) setSimResult(res);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [doc.workspace_dir, previewSource, userName, mergedVars, mergedToggles]);

  const rendered = useMemo(() => {
    const text = simResult ? simResult.after_regex : previewSource;
    return renderPreviewHtml(text, doc.background_html, doc.workspace_dir, doc.assets);
  }, [simResult, previewSource, doc.background_html, doc.workspace_dir, doc.assets]);

  const mobileSrcDoc = useMemo(
    () => buildMobileFrameSrcDoc(rendered.html, rendered.scopedCss, theme),
    [rendered.html, rendered.scopedCss, theme],
  );

  const varKeys = useMemo(() => Object.keys(mergedVars).sort(), [mergedVars]);
  const labCount = varKeys.length + toggleItems.length;

  const handleAddVar = () => {
    const k = newVarName.trim();
    if (!k) return;
    setVarOverrides((prev) => ({ ...prev, [k]: prev[k] ?? '' }));
    setNewVarName('');
  };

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
          <button
            type="button"
            className={`btn-ghost${labOpen ? ' active' : ''}`}
            onClick={() => setLabOpen((v) => !v)}
            title="CBS 변수와 토글 값을 바꾸며 실시간으로 분기·상태창 테스트"
          >
            <SlidersHorizontal size={14} />
            <span>변수·토글 실험{labCount > 0 ? ` (${labCount})` : ''}</span>
          </button>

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

      {labOpen && (
        <div className="preview-lab-bar" aria-label="실시간 변수 및 토글 실험 바">
          <div className="preview-lab-head">
            <div className="preview-topbar-group">
              <label className="preview-lab-inline" htmlFor="lab-user-name">
                <span>{'{{user}}'}</span>
                <input
                  id="lab-user-name"
                  className="text-input"
                  style={{ width: 120, height: 30 }}
                  value={userName}
                  onChange={(e) => setUserName(e.target.value)}
                />
              </label>

              <div className="preview-lab-inline">
                <input
                  aria-label="새 테스트 변수 이름"
                  className="text-input mono"
                  style={{ width: 140, height: 30 }}
                  value={newVarName}
                  onChange={(e) => setNewVarName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault();
                      handleAddVar();
                    }
                  }}
                  placeholder="변수 추가..."
                />
                <button
                  type="button"
                  className="btn-subtle"
                  style={{ height: 30, padding: '0 10px' }}
                  onClick={handleAddVar}
                >
                  <Plus size={13} />
                  <span>추가</span>
                </button>
              </div>
            </div>

            <button
              type="button"
              className="btn-ghost"
              style={{ height: 30 }}
              onClick={() => {
                setUserName('User');
                setVarOverrides({});
                setToggleOverrides({});
              }}
            >
              <RotateCcw size={13} />
              <span>기본값 초기화</span>
            </button>
          </div>

          <div className="preview-lab-grid">
            {varKeys.map((key) => (
              <div key={`var-${key}`} className="preview-lab-field">
                <label htmlFor={`lab-var-${key}`} className="mono-cell">
                  {key}
                </label>
                <input
                  id={`lab-var-${key}`}
                  className="text-input"
                  style={{ height: 30 }}
                  value={mergedVars[key] ?? ''}
                  onChange={(e) => setVarOverrides((prev) => ({ ...prev, [key]: e.target.value }))}
                  placeholder="(비어 있음)"
                />
              </div>
            ))}

            {toggleItems.map((item) => (
              <div key={`tog-${item.key}`} className="preview-lab-field">
                <label htmlFor={`lab-tog-${item.key}`}>{item.label || item.key}</label>
                {item.type === 'select' ? (
                  <select
                    id={`lab-tog-${item.key}`}
                    className="select-input"
                    style={{ height: 30 }}
                    value={mergedToggles[item.key] ?? '0'}
                    onChange={(e) =>
                      setToggleOverrides((prev) => ({ ...prev, [item.key]: e.target.value }))
                    }
                  >
                    {item.options.map((opt, idx) => (
                      <option key={`${item.key}-${idx}`} value={String(idx)}>
                        {idx}: {opt}
                      </option>
                    ))}
                  </select>
                ) : item.type === 'toggle' ? (
                  <label className="prop-check" style={{ paddingTop: 0, height: 30 }}>
                    <input
                      id={`lab-tog-${item.key}`}
                      type="checkbox"
                      checked={mergedToggles[item.key] === '1'}
                      onChange={(e) =>
                        setToggleOverrides((prev) => ({
                          ...prev,
                          [item.key]: e.target.checked ? '1' : '0',
                        }))
                      }
                    />
                    <span>{mergedToggles[item.key] === '1' ? '켜짐 (1)' : '꺼짐 (0)'}</span>
                  </label>
                ) : (
                  <input
                    id={`lab-tog-${item.key}`}
                    className="text-input"
                    style={{ height: 30 }}
                    value={mergedToggles[item.key] ?? ''}
                    onChange={(e) =>
                      setToggleOverrides((prev) => ({ ...prev, [item.key]: e.target.value }))
                    }
                  />
                )}
              </div>
            ))}

            {varKeys.length === 0 && toggleItems.length === 0 && (
              <span style={{ color: 'var(--ink-muted)', fontSize: 'var(--text-sm)' }}>
                감지된 변수나 토글이 없습니다. 위 입력칸에서 임시 변수를 추가해 테스트할 수
                있습니다.
              </span>
            )}
          </div>
        </div>
      )}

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
