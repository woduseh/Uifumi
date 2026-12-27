// @vitest-environment jsdom
import { undo } from '@codemirror/commands';
import { EditorView } from '@codemirror/view';
import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { DiagnosticFinding } from '../../lib/types';
import { CodeEditorInner } from '../CodeEditorInner';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// jsdom has no layout engine. Run real editor transactions without letting
// CodeMirror's deferred layout pass call Range.getClientRects().
beforeEach(() => {
  vi.useFakeTimers({ toFake: ['requestAnimationFrame', 'cancelAnimationFrame'] });
});
afterEach(() => {
  vi.useRealTimers();
});

it('maps the active selection and undo history through an external change without echoing it', async () => {
  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  const onChange = vi.fn();
  const render = (value: string, diagnostics?: DiagnosticFinding[]) =>
    act(async () =>
      root.render(
        <CodeEditorInner
          docKey="description"
          language="plain"
          value={value}
          onChange={onChange}
          diagnostics={diagnostics}
        />,
      ),
    );

  try {
    const original = '첫째 줄\n둘째 줄\n셋째 줄';
    await render(original);
    const content = host.querySelector<HTMLElement>('.cm-content');
    const view = content && EditorView.findFromDOM(content);
    if (!view) throw new Error('Editor not mounted');
    const start = original.indexOf('둘째');
    const local = original.replace('둘째', '내 둘째');
    await act(async () => {
      view.dispatch({
        changes: { from: start, insert: '내 ' },
        selection: { anchor: start + 4, head: start },
      });
    });
    await render(local);
    expect(onChange).toHaveBeenCalledExactlyOnceWith(local);
    view.scrollDOM.scrollTop = 80;
    await render(local, [
      {
        section: 'cbs',
        code: 'test',
        severity: 'warning',
        file: 'description.md',
        line: 2,
        column: 1,
        message: 'diagnosis',
      },
    ]);
    expect(view.state.selection.main.anchor).toBe(start + 4);
    expect(view.scrollDOM.scrollTop).toBe(80);
    const prefix = '새 줄 🐈\n';
    const suffix = '\n새 결말';
    await render((prefix + local + suffix).replaceAll('\n', '\r\n'));
    expect(EditorView.findFromDOM(content)).toBe(view);
    expect(view.state.doc.toString()).toBe(prefix + local + suffix);
    expect(view.state.selection.main.anchor).toBe(start + prefix.length + 4);
    expect(view.state.selection.main.head).toBe(start + prefix.length);
    expect(view.scrollDOM.scrollTop).toBe(80);
    expect(onChange).toHaveBeenCalledTimes(1);
    await act(async () => {
      expect(undo(view)).toBe(true);
    });
    expect(view.state.doc.toString()).toBe(prefix + original + suffix);
    expect(onChange).toHaveBeenLastCalledWith(prefix + original + suffix);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it.each([
  [2, 5],
  [5, 2],
])('allows typing when a reload replaces selection %i to %i', async (anchor, head) => {
  const host = document.body.appendChild(document.createElement('div'));
  const root = createRoot(host);
  const onChange = vi.fn();
  const render = (value: string) =>
    act(async () =>
      root.render(
        <CodeEditorInner docKey="description" language="plain" value={value} onChange={onChange} />,
      ),
    );
  try {
    await render('0123456789');
    const content = host.querySelector<HTMLElement>('.cm-content');
    const view = content && EditorView.findFromDOM(content);
    if (!view) throw new Error('Editor not mounted');
    view.dispatch({ selection: { anchor, head } });
    await render('hello there');
    expect(view.state.selection.main.empty).toBe(true);
    expect(onChange).not.toHaveBeenCalled();
    view.dispatch(view.state.replaceSelection('!'));
    expect(onChange).toHaveBeenCalledExactlyOnceWith('hello there!');
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
