import { type Extension, RangeSetBuilder } from '@codemirror/state';
import {
  Decoration,
  type DecorationSet,
  type EditorView,
  ViewPlugin,
  type ViewUpdate,
} from '@codemirror/view';

const commentMark = Decoration.mark({ class: 'cm-cbs-comment' });
const blockMark = Decoration.mark({ class: 'cm-cbs-block' });
const varMark = Decoration.mark({ class: 'cm-cbs-var' });

function buildCbsDecorations(view: EditorView): DecorationSet {
  const builder = new RangeSetBuilder<Decoration>();
  for (const { from, to } of view.visibleRanges) {
    const slice = view.state.doc.sliceString(from, to);
    const re =
      /\{\{(\/\/[\s\S]*?|#[\w:-]+|\/[\w:-]*|:else\b|(?:get|set|add|setdefault)?(?:temp|global)?var::[^}]+)\}\}/gi;
    let match: RegExpExecArray | null = re.exec(slice);
    while (match !== null) {
      const start = from + match.index;
      const end = start + match[0].length;
      const body = match[1] ?? '';
      if (body.startsWith('//')) {
        builder.add(start, end, commentMark);
      } else if (body.startsWith('#') || body.startsWith('/') || body.startsWith(':else')) {
        builder.add(start, end, blockMark);
      } else {
        builder.add(start, end, varMark);
      }
      match = re.exec(slice);
    }
  }
  return builder.finish();
}

export const cbsHighlightExtension: Extension = ViewPlugin.fromClass(
  class {
    decorations: DecorationSet;
    constructor(view: EditorView) {
      this.decorations = buildCbsDecorations(view);
    }
    update(update: ViewUpdate) {
      if (update.docChanged || update.viewportChanged) {
        this.decorations = buildCbsDecorations(update.view);
      }
    }
  },
  {
    decorations: (plugin) => plugin.decorations,
  },
);

export function extractCbsVariables(text: string): string[] {
  const found = new Set<string>();
  const re =
    /\{\{(?:getvar|setvar|addvar|setdefaultvar|var|gettempvar|settempvar|getglobalvar)::([^:}]+)(?:::[^}]*)?\}\}/gi;
  let m: RegExpExecArray | null = re.exec(text);
  while (m !== null) {
    const name = m[1]?.trim();
    if (name && !name.includes('{{')) found.add(name);
    m = re.exec(text);
  }
  return [...found];
}
