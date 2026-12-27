import { defaultKeymap, history, historyKeymap } from '@codemirror/commands';
import { html } from '@codemirror/lang-html';
import { markdown } from '@codemirror/lang-markdown';
import { bracketMatching, indentOnInput, syntaxHighlighting } from '@codemirror/language';
import { searchKeymap } from '@codemirror/search';
import {
  Annotation,
  type ChangeSet,
  Compartment,
  EditorState,
  type Extension,
  Transaction,
} from '@codemirror/state';
import { EditorView, keymap, lineNumbers, placeholder } from '@codemirror/view';
import { classHighlighter } from '@lezer/highlight';
import { AlertCircle, AlertTriangle } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { cbsHighlightExtension } from '../lib/cbs-lang';
import {
  createInlineDiagnosticsExtension,
  scrollEditorToLine,
  setDiagnosticsEffect,
  varsForFile,
} from '../lib/cm-diagnostics';
import { estimateTokensClient } from '../lib/format';
import { luaLanguage } from '../lib/lua-lang';
import type { DiagnosticFinding, VarLocation } from '../lib/types';

export interface CodeEditorProps {
  docKey: string;
  value: string;
  onChange: (next: string) => void;
  language?: 'markdown' | 'html' | 'lua' | 'plain';
  prose?: boolean;
  bordered?: boolean;
  placeholderText?: string;
  filePath?: string;
  varReferences?: Record<string, VarLocation[]>;
  diagnostics?: DiagnosticFinding[];
  focusLine?: { line: number; nonce: number } | null;
  onJumpFile?: (file: string, line?: number) => void;
}

const externalSyncAnnotation = Annotation.define<boolean>();

function changedSpan(current: string, next: string, offset = 0) {
  let from = 0;
  while (from < current.length && current[from] === next[from]) from++;
  let to = current.length;
  let end = next.length;
  while (to > from && end > from && current[to - 1] === next[end - 1]) {
    to--;
    end--;
  }
  return { from: offset + from, to: offset + to, insert: next.slice(from, end) };
}

function preserveScroll(view: EditorView, changes: ChangeSet, head: number) {
  if (view.scrollDOM.scrollTop || view.scrollDOM.scrollLeft) {
    return view.scrollSnapshot().map(changes);
  }
  // Sheet editors grow with their contents. Keep the focused line at its
  // visible offset in the outer sheet, even when a diagnosis arrives before
  // CodeMirror gets to measure the new document.
  const sheet = view.hasFocus && view.dom.closest<HTMLElement>('.sheet-scroll');
  if (!sheet) return;
  const bounds = sheet.getBoundingClientRect();
  const caret = view.coordsAtPos(view.state.selection.main.head);
  if (caret && caret.top >= bounds.top && caret.bottom <= bounds.bottom) {
    return EditorView.scrollIntoView(head, { y: 'start', yMargin: caret.top - bounds.top });
  }
}

function syncEditorText(view: EditorView, value: string) {
  const { state } = view;
  const current = state.doc.toString();
  const next = value.replace(/\r\n?/g, '\n');
  if (current === next) return;
  const range = state.selection.main;
  const span = changedSpan(current, next);
  let edits = [span];
  // When both ends change, leave the active lines and their undo history
  // untouched if we can still locate them unambiguously.
  if (span.from <= range.from && span.to >= range.to) {
    const start = state.doc.lineAt(range.from).from;
    const end = state.doc.lineAt(range.to).to;
    const text = current.slice(start, end);
    const at = text ? next.indexOf(text) : -1;
    if (
      at >= 0 &&
      next.lastIndexOf(text) === at &&
      current.indexOf(text) === current.lastIndexOf(text)
    ) {
      edits = [
        changedSpan(current.slice(0, start), next.slice(0, at)),
        changedSpan(current.slice(end), next.slice(at + text.length), end),
      ];
    }
  }
  const changes = state.changes(edits);
  const mapped = range.map(changes);
  view.dispatch({
    changes,
    // If a replacement swallowed the selection, mapping its endpoints
    // independently can invert the range and break the next keystroke.
    selection: mapped.from > mapped.to ? { anchor: mapped.from } : undefined,
    effects: mapped.from <= mapped.to ? preserveScroll(view, changes, mapped.head) : undefined,
    annotations: [Transaction.addToHistory.of(false), externalSyncAnnotation.of(true)],
  });
}

const CBS_SNIPPETS: Array<{ label: string; snippet: string }> = [
  { label: '#when', snippet: '{{#when::조건}}\n내용\n{{:else}}\n대체\n{{/}}' },
  { label: 'getvar', snippet: '{{getvar::변수명}}' },
  { label: 'setvar', snippet: '{{setvar::변수명::값}}' },
  { label: '주석', snippet: '{{// 주석 내용 }}' },
];

function readIsDarkTheme(): boolean {
  return typeof document !== 'undefined' && document.documentElement.dataset.theme === 'dark';
}

function createEditorThemeExtension(dark: boolean): Extension {
  return EditorView.theme(
    {
      '&': {
        backgroundColor: 'var(--bg-sheet)',
        color: 'var(--ink-primary)',
      },
      '.cm-content': {
        caretColor: 'var(--accent)',
      },
      '.cm-cursor, .cm-dropCursor': {
        borderLeftColor: 'var(--accent)',
        borderLeftWidth: '1.5px',
      },
      '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection': {
        backgroundColor: 'var(--cm-selection)',
      },
      '.cm-panels': {
        backgroundColor: 'var(--bg-subtle)',
        color: 'var(--ink-primary)',
        borderColor: 'var(--hairline)',
      },
      '.cm-panels input, .cm-panels button': {
        color: 'var(--ink-primary)',
        backgroundColor: 'var(--bg-raised)',
        borderColor: 'var(--hairline-strong)',
      },
      '.cm-searchMatch': {
        backgroundColor: 'var(--warning-tint)',
      },
      '.cm-activeLine': {
        backgroundColor: 'transparent',
      },
    },
    { dark },
  );
}

function EditorSurface({
  value,
  onChange,
  language,
  prose,
  placeholderText,
  diagnostics,
  focusLine,
  viewOutRef,
}: {
  value: string;
  onChange: (next: string) => void;
  language: 'markdown' | 'html' | 'lua' | 'plain';
  prose: boolean;
  placeholderText?: string;
  diagnostics?: DiagnosticFinding[];
  focusLine?: { line: number; nonce: number } | null;
  viewOutRef: React.MutableRefObject<EditorView | null>;
}) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const initialValueRef = useRef(value);
  const lastEmittedRef = useRef<string | null>(value);
  const placeholderRef = useRef(placeholderText);
  const onChangeRef = useRef(onChange);
  const themeCompartmentRef = useRef(new Compartment());
  const lastFocusNonceRef = useRef<number | null>(null);
  onChangeRef.current = onChange;

  useEffect(() => {
    const parent = hostRef.current;
    if (!parent) return;

    const extensions: Extension[] = [
      history(),
      bracketMatching(),
      indentOnInput(),
      syntaxHighlighting(classHighlighter),
      themeCompartmentRef.current.of(createEditorThemeExtension(readIsDarkTheme())),
      createInlineDiagnosticsExtension(),
      EditorView.lineWrapping,
      keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap]),
      EditorView.updateListener.of((update) => {
        if (
          update.docChanged &&
          !update.transactions.every((tr) => tr.annotation(externalSyncAnnotation))
        ) {
          const nextText = update.state.doc.toString();
          lastEmittedRef.current = nextText;
          onChangeRef.current(nextText);
        }
      }),
    ];

    if (!prose) extensions.push(lineNumbers());
    if (placeholderRef.current) extensions.push(placeholder(placeholderRef.current));
    if (language === 'markdown') extensions.push(markdown(), cbsHighlightExtension);
    else if (language === 'html') extensions.push(html(), cbsHighlightExtension);
    else if (language === 'lua') extensions.push(luaLanguage);
    else if (language === 'plain') extensions.push(cbsHighlightExtension);

    const state = EditorState.create({ doc: initialValueRef.current, extensions });
    const view = new EditorView({ state, parent });
    viewOutRef.current = view;

    const observer = new MutationObserver(() => {
      view.dispatch({
        effects: themeCompartmentRef.current.reconfigure(
          createEditorThemeExtension(readIsDarkTheme()),
        ),
      });
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });

    return () => {
      observer.disconnect();
      view.destroy();
      viewOutRef.current = null;
    };
  }, [language, prose, viewOutRef]);

  useEffect(() => {
    const view = viewOutRef.current;
    if (!view) return;
    if (lastEmittedRef.current === value) return;
    lastEmittedRef.current = value;
    syncEditorText(view, value);
  }, [value, viewOutRef]);

  useEffect(() => {
    const view = viewOutRef.current;
    if (!view) return;
    view.dispatch({ effects: setDiagnosticsEffect.of(diagnostics ?? []) });
  }, [diagnostics, viewOutRef]);

  useEffect(() => {
    const view = viewOutRef.current;
    if (!view || !focusLine || focusLine.nonce === lastFocusNonceRef.current) return;
    lastFocusNonceRef.current = focusLine.nonce;
    scrollEditorToLine(view, focusLine.line);
    view.focus();
  }, [focusLine, viewOutRef]);

  return <div ref={hostRef} className={`cm-host${prose ? ' prose' : ''}`} />;
}

export function CodeEditorInner({
  docKey,
  value,
  onChange,
  language = 'markdown',
  prose = false,
  bordered = false,
  placeholderText,
  filePath,
  varReferences,
  diagnostics,
  focusLine,
  onJumpFile,
}: CodeEditorProps) {
  const viewRef = useRef<EditorView | null>(null);
  const [selectedVar, setSelectedVar] = useState<string | null>(null);
  const [diagCursor, setDiagCursor] = useState(0);

  const supportsCbs = language === 'markdown' || language === 'html';

  const detectedVars = useMemo(() => {
    if (!varReferences) return [];
    if (filePath) return varsForFile(varReferences, filePath);
    return Object.keys(varReferences)
      .filter((name) => value.includes(name))
      .sort((a, b) => a.localeCompare(b));
  }, [filePath, value, varReferences]);

  const activeRefs = selectedVar && varReferences ? (varReferences[selectedVar] ?? []) : [];

  const diagSummary = useMemo(() => {
    if (!diagnostics || diagnostics.length === 0) return null;
    let errors = 0;
    let warnings = 0;
    for (const d of diagnostics) {
      if (d.severity === 'error') errors += 1;
      else if (d.severity === 'warning') warnings += 1;
    }
    return { total: diagnostics.length, errors, warnings };
  }, [diagnostics]);

  const jumpNextDiagnostic = () => {
    const view = viewRef.current;
    if (!view || !diagnostics || diagnostics.length === 0) return;
    const idx = diagCursor % diagnostics.length;
    const item = diagnostics[idx];
    if (item) {
      scrollEditorToLine(view, item.line);
      view.focus();
      setDiagCursor((idx + 1) % diagnostics.length);
    }
  };

  const insertSnippet = (snippet: string) => {
    const view = viewRef.current;
    if (!view) return;
    const sel = view.state.selection.main;
    view.dispatch({
      changes: { from: sel.from, to: sel.to, insert: snippet },
      selection: { anchor: sel.from + snippet.length },
    });
    view.focus();
  };

  const charCount = value.length;
  const estTokens = estimateTokensClient(value);

  const diagBadgeButton = diagSummary ? (
    <button
      type="button"
      className={`editor-diag-btn${diagSummary.errors > 0 ? ' has-error' : ''}`}
      title="클릭해 이 파일의 다음 진단 위치로 이동"
      onClick={jumpNextDiagnostic}
    >
      {diagSummary.errors > 0 ? <AlertCircle size={13} /> : <AlertTriangle size={13} />}
      <span>
        {diagSummary.errors > 0 ? `오류 ${diagSummary.errors}` : ''}
        {diagSummary.errors > 0 && diagSummary.warnings > 0 ? ' · ' : ''}
        {diagSummary.warnings > 0 ? `경고 ${diagSummary.warnings}` : ''}
        {diagSummary.errors === 0 && diagSummary.warnings === 0 ? `정보 ${diagSummary.total}` : ''}
      </span>
    </button>
  ) : null;

  return (
    <div className={`editor-wrap${bordered ? ' bordered' : ''}`}>
      {supportsCbs && !bordered && (
        <div className="editor-toolbar">
          <div className="editor-toolbar-group">
            <span className="var-jump-label">CBS 삽입</span>
            {CBS_SNIPPETS.map((item) => (
              <button
                key={item.label}
                type="button"
                className="snippet-btn"
                onClick={() => insertSnippet(item.snippet)}
              >
                {item.label}
              </button>
            ))}
          </div>
          <div className="editor-toolbar-group" style={{ gap: 10 }}>
            {diagBadgeButton}
            <span className="var-jump-label">
              {charCount.toLocaleString()}자 / 약 {estTokens.toLocaleString()} 토큰
            </span>
          </div>
        </div>
      )}

      {!supportsCbs && !bordered && diagBadgeButton && (
        <div className="editor-toolbar">
          <div className="editor-toolbar-group">{diagBadgeButton}</div>
          <span className="var-jump-label">
            {charCount.toLocaleString()}자 / 약 {estTokens.toLocaleString()} 토큰
          </span>
        </div>
      )}

      <EditorSurface
        key={`${docKey}:${language}:${prose}`}
        value={value}
        onChange={onChange}
        language={language}
        prose={prose}
        placeholderText={placeholderText}
        diagnostics={diagnostics}
        focusLine={focusLine}
        viewOutRef={viewRef}
      />

      {detectedVars.length > 0 && varReferences && (
        <div className="var-jump-bar">
          <span className="var-jump-label">참조 변수</span>
          {detectedVars.map((name) => (
            <button
              key={name}
              type="button"
              className="var-jump-btn"
              onClick={() => setSelectedVar((prev) => (prev === name ? null : name))}
            >
              {name} ({varReferences[name]?.length ?? 0})
            </button>
          ))}
        </div>
      )}
      {selectedVar && activeRefs.length > 0 && onJumpFile && (
        <div className="var-jump-bar">
          <span className="var-jump-label">{selectedVar} 사용 위치</span>
          {activeRefs.map((loc, idx) => (
            <button
              key={`${loc.file}-${loc.line}-${idx}`}
              type="button"
              className="var-jump-btn"
              onClick={() => {
                onJumpFile(loc.file, loc.line);
                setSelectedVar(null);
              }}
            >
              {loc.file}:{loc.line} ({loc.access})
            </button>
          ))}
        </div>
      )}
      {bordered && (
        <div className="editor-statusbar">
          <span>
            {charCount.toLocaleString()}자 / 약 {estTokens.toLocaleString()} 토큰
          </span>
          {diagBadgeButton}
        </div>
      )}
    </div>
  );
}
