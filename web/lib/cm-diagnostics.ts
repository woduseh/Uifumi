import {
  type Extension,
  RangeSetBuilder,
  StateEffect,
  StateField,
  type Text,
} from '@codemirror/state';
import {
  Decoration,
  type DecorationSet,
  EditorView,
  type Tooltip,
  hoverTooltip,
} from '@codemirror/view';
import type { DiagnosticFinding, VarLocation } from './types';

export const setDiagnosticsEffect = StateEffect.define<DiagnosticFinding[]>();

interface ResolvedDiagnostic {
  from: number;
  to: number;
  finding: DiagnosticFinding;
}

function severityClass(sev: DiagnosticFinding['severity']): string {
  if (sev === 'error') return 'cm-diag-error';
  if (sev === 'info') return 'cm-diag-info';
  return 'cm-diag-warning';
}

function severityLabel(sev: DiagnosticFinding['severity']): string {
  if (sev === 'error') return '오류';
  if (sev === 'info') return '정보';
  return '경고';
}

function computeFindingRange(
  doc: Text,
  finding: DiagnosticFinding,
): { from: number; to: number } | null {
  if (doc.lines === 0) return null;
  const lineNum = Math.min(Math.max(1, finding.line || 1), doc.lines);
  const line = doc.line(lineNum);
  const text = line.text;
  if (text.length === 0) return null;

  const colOffset = Math.min(Math.max(0, (finding.column || 1) - 1), Math.max(0, text.length - 1));
  const from = line.from + colOffset;

  if (finding.end_line !== undefined && finding.end_column !== undefined) {
    const endLineNum = Math.min(Math.max(lineNum, finding.end_line), doc.lines);
    const endLine = doc.line(endLineNum);
    const endColOffset = Math.min(Math.max(0, finding.end_column - 1), endLine.text.length);
    const to = endLine.from + endColOffset;
    if (to > from) {
      return { from, to };
    }
  }

  // Fallback for line-level diagnostics without an explicit end span
  if ((finding.column || 1) <= 1) {
    if (text.startsWith('{{')) {
      const closeIdx = text.indexOf('}}', 2);
      if (closeIdx >= 0) {
        return { from: line.from, to: line.from + closeIdx + 2 };
      }
    }
    const leadWs = text.length - text.trimStart().length;
    const trimmedEnd = text.trimEnd().length;
    if (trimmedEnd > leadWs) {
      return { from: line.from + leadWs, to: line.from + trimmedEnd };
    }
    return { from: line.from, to: line.to };
  }

  if (text.slice(colOffset, colOffset + 2) === '{{') {
    const closeIdx = text.indexOf('}}', colOffset + 2);
    if (closeIdx >= 0) {
      return { from, to: line.from + closeIdx + 2 };
    }
  }

  const rest = text.slice(colOffset);
  const tokenMatch = rest.match(/^(?:[A-Za-z0-9_가-힣]+|\{\{[^}]*\}\}?|\S+)/);
  const len = Math.max(1, tokenMatch?.[0].length ?? 1);
  return {
    from,
    to: Math.min(line.to, from + len),
  };
}

function buildResolved(doc: Text, findings: DiagnosticFinding[]): ResolvedDiagnostic[] {
  const items: ResolvedDiagnostic[] = [];
  for (const finding of findings) {
    const range = computeFindingRange(doc, finding);
    if (range && range.to > range.from) {
      items.push({ from: range.from, to: range.to, finding });
    }
  }
  items.sort((a, b) => a.from - b.from || a.to - b.to);
  return items;
}

function buildDecorations(items: ResolvedDiagnostic[]): DecorationSet {
  const builder = new RangeSetBuilder<Decoration>();
  for (const item of items) {
    builder.add(
      item.from,
      item.to,
      Decoration.mark({
        class: severityClass(item.finding.severity),
      }),
    );
  }
  return builder.finish();
}

interface DiagnosticsState {
  findings: DiagnosticFinding[];
  resolved: ResolvedDiagnostic[];
  decos: DecorationSet;
}

const diagnosticsField = StateField.define<DiagnosticsState>({
  create() {
    return { findings: [], resolved: [], decos: Decoration.none };
  },
  update(value, tr) {
    let nextFindings = value.findings;
    let needsRebuild = tr.docChanged;
    for (const effect of tr.effects) {
      if (effect.is(setDiagnosticsEffect)) {
        nextFindings = effect.value;
        needsRebuild = true;
      }
    }
    if (!needsRebuild) return value;
    const resolved = buildResolved(tr.state.doc, nextFindings);
    return {
      findings: nextFindings,
      resolved,
      decos: buildDecorations(resolved),
    };
  },
  provide: (field) => EditorView.decorations.from(field, (state) => state.decos),
});

const diagnosticsHover = hoverTooltip(
  (view, pos): Tooltip | null => {
    const { resolved } = view.state.field(diagnosticsField);
    const matches = resolved.filter((item) => pos >= item.from && pos <= item.to);
    if (matches.length === 0) return null;

    const first = matches[0];
    return {
      pos: first.from,
      end: first.to,
      above: true,
      create() {
        const dom = document.createElement('div');
        dom.className = 'cm-diag-tooltip';
        for (const m of matches) {
          const row = document.createElement('div');
          row.className = 'cm-diag-tooltip-row';

          const head = document.createElement('div');
          head.className = 'cm-diag-tooltip-head';

          const sev = document.createElement('span');
          sev.className = `cm-diag-tooltip-sev ${m.finding.severity}`;
          sev.textContent = severityLabel(m.finding.severity);

          const code = document.createElement('code');
          code.className = 'cm-diag-tooltip-code';
          code.textContent = m.finding.code;

          head.appendChild(sev);
          head.appendChild(code);

          const msg = document.createElement('div');
          msg.className = 'cm-diag-tooltip-msg';
          msg.textContent = m.finding.message;

          row.appendChild(head);
          row.appendChild(msg);
          dom.appendChild(row);
        }
        return { dom };
      },
    };
  },
  { hoverTime: 180 },
);

export function createInlineDiagnosticsExtension(): Extension {
  return [diagnosticsField, diagnosticsHover];
}

export function scrollEditorToLine(view: EditorView, lineNumber: number): void {
  if (view.state.doc.lines === 0) return;
  const clamped = Math.min(Math.max(1, lineNumber), view.state.doc.lines);
  const line = view.state.doc.line(clamped);
  view.dispatch({
    selection: { anchor: line.from },
    effects: EditorView.scrollIntoView(line.from, { y: 'center' }),
  });
}

export function filterFindingsForFile(
  findings: readonly DiagnosticFinding[] | undefined,
  filePath: string | undefined,
): DiagnosticFinding[] {
  if (!findings || findings.length === 0 || !filePath) return [];
  const norm = filePath.replace(/\\/g, '/');
  return findings.filter((f) => f.file.replace(/\\/g, '/') === norm);
}

export function varsForFile(
  varReferences: Record<string, VarLocation[]> | undefined,
  filePath: string | undefined,
): string[] {
  if (!varReferences || !filePath) return [];
  const norm = filePath.replace(/\\/g, '/');
  const found: string[] = [];
  for (const [name, locs] of Object.entries(varReferences)) {
    if (locs.some((loc) => loc.file.replace(/\\/g, '/') === norm)) {
      found.push(name);
    }
  }
  return found.sort((a, b) => a.localeCompare(b));
}
