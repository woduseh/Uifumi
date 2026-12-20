import { EditorState } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { describe, expect, it } from 'vitest';
import {
  createInlineDiagnosticsExtension,
  filterFindingsForFile,
  setDiagnosticsEffect,
  varsForFile,
} from '../cm-diagnostics';
import type { DiagnosticFinding } from '../types';

function makeFinding(overrides: Partial<DiagnosticFinding>): DiagnosticFinding {
  return {
    section: 'cbs',
    code: 'cbs.unclosed-block',
    severity: 'error',
    file: 'lorebook/Alpha.md',
    line: 1,
    column: 1,
    message: '닫히지 않은 블록',
    ...overrides,
  };
}

describe('cm-diagnostics', () => {
  it('filters findings and variable references normalizing Windows and POSIX path separators', () => {
    const findings: DiagnosticFinding[] = [
      makeFinding({ file: 'lorebook\\Alpha.md' }),
      makeFinding({ file: 'lorebook/Beta.md' }),
      makeFinding({ file: 'first-message.md' }),
    ];

    expect(filterFindingsForFile(findings, 'lorebook/Alpha.md')).toHaveLength(1);
    expect(filterFindingsForFile(findings, 'lorebook\\Alpha.md')).toHaveLength(1);
    expect(filterFindingsForFile(findings, undefined)).toEqual([]);

    const refs = {
      hp: [{ file: 'lorebook\\Alpha.md', line: 1, access: 'read', scope: 'chat' }],
      mp: [{ file: 'lorebook/Beta.md', line: 2, access: 'write', scope: 'chat' }],
      affection: [{ file: 'lorebook/Alpha.md', line: 4, access: 'read', scope: 'chat' }],
    };
    expect(varsForFile(refs, 'lorebook/Alpha.md')).toEqual(['affection', 'hp']);
  });

  it('creates CodeMirror range decorations from explicit end_line/end_column spans and fallbacks', () => {
    const docText = 'HP is {{getvar::missing_hp}} today\n{{#when::var::ok}}';
    const state = EditorState.create({
      doc: docText,
      extensions: [createInlineDiagnosticsExtension()],
    });

    const next = state.update({
      effects: setDiagnosticsEffect.of([
        makeFinding({
          section: 'variables',
          code: 'vars.undefined-read',
          severity: 'warning',
          line: 1,
          column: 7,
          end_line: 1,
          end_column: 29,
          message: "변수 'missing_hp'은(는) 읽기만 있습니다.",
        }),
        makeFinding({
          line: 2,
          column: 1,
          message: '닫히지 않은 블록',
        }),
      ]),
    }).state;

    const decoField = next.facet(EditorView.decorations);
    expect(decoField.length).toBeGreaterThan(0);
    const decoSet =
      typeof decoField[0] === 'function'
        ? decoField[0]({ state: next } as unknown as EditorView)
        : decoField[0];
    const ranges: Array<{ from: number; to: number; cls: string }> = [];
    const iter = decoSet.iter();
    while (iter.value) {
      ranges.push({
        from: iter.from,
        to: iter.to,
        cls: (iter.value.spec as { class?: string }).class ?? '',
      });
      iter.next();
    }

    expect(ranges).toHaveLength(2);
    expect(docText.slice(ranges[0].from, ranges[0].to)).toBe('{{getvar::missing_hp}}');
    expect(ranges[0].cls).toBe('cm-diag-warning');
    expect(docText.slice(ranges[1].from, ranges[1].to)).toBe('{{#when::var::ok}}');
    expect(ranges[1].cls).toBe('cm-diag-error');
  });
});
