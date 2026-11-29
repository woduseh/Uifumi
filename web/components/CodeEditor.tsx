import { Suspense, lazy } from 'react';
import type { CodeEditorProps } from './CodeEditorInner';

const CodeEditorInner = lazy(() =>
  import('./CodeEditorInner').then((m) => ({ default: m.CodeEditorInner })),
);

export type { CodeEditorProps };

export function CodeEditor(props: CodeEditorProps) {
  return (
    <Suspense
      fallback={
        <div className={`editor-wrap${props.bordered ? ' bordered' : ''}`}>
          <div className="empty-state">편집기를 불러오는 중...</div>
        </div>
      }
    >
      <CodeEditorInner {...props} />
    </Suspense>
  );
}
