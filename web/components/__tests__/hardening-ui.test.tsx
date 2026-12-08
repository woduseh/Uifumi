// @vitest-environment jsdom
import { act, useEffect } from 'react';
import { type Root, createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { SaveConflict, WorkspaceDocument } from '../../lib/types';

// Let React 19 know act() is enabled in this jsdom test environment.
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../CodeEditor', () => ({
  CodeEditor: ({ value, onChange }: { value: string; onChange: (v: string) => void }) => (
    <textarea
      data-testid="mock-code-editor"
      value={value}
      onChange={(e) => onChange(e.target.value)}
    />
  ),
}));

const apiMocks = vi.hoisted(() => ({
  loadWorkspace: vi.fn(),
  closeWorkspaceSession: vi.fn().mockResolvedValue({ ok: true }),
  reloadWorkspacePaths: vi.fn(),
  patchWorkspace: vi.fn(),
  diagnoseWorkspace: vi.fn().mockResolvedValue({
    ok: true,
    error_count: 0,
    warning_count: 0,
    findings: [],
    var_references: {},
  }),
  subscribeExternalChanges: vi.fn(),
  externalChangeHandler: null as null | ((dir: string, paths?: string[]) => void),
}));

vi.mock('../../lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/api')>();
  return {
    ...actual,
    loadWorkspace: apiMocks.loadWorkspace,
    closeWorkspaceSession: apiMocks.closeWorkspaceSession,
    reloadWorkspacePaths: apiMocks.reloadWorkspacePaths,
    patchWorkspace: apiMocks.patchWorkspace,
    diagnoseWorkspace: apiMocks.diagnoseWorkspace,
    subscribeExternalChanges: vi.fn((cb: (dir: string, paths?: string[]) => void) => {
      apiMocks.externalChangeHandler = cb;
      return Promise.resolve(() => {
        if (apiMocks.externalChangeHandler === cb) apiMocks.externalChangeHandler = null;
      });
    }),
  };
});

import { useWorkspaceSession } from '../../hooks/useWorkspaceSession';
import { ConflictModal } from '../ConflictModal';
import { ErrorBoundary } from '../ErrorBoundary';
import { Modal } from '../Modal';
import { RisupStudio } from '../RisupStudio';
import { Select } from '../Select';

function makeRisupDoc(): WorkspaceDocument {
  return {
    workspace_dir: 'C:/work/preset',
    kind: 'risup',
    manifest: { name: 'TestPreset', tags: [] },
    description: 'main prompt',
    first_message: 'jb',
    global_note: '',
    creator_notes: '',
    example_message: '',
    variables: 'a=1\n',
    toggles: 'opt=옵션=toggle\n',
    background_html: '',
    greetings: [],
    lorebook: [],
    lua_triggers: [],
    regex_scripts: [],
    trigger_scripts: [],
    prompts: [
      {
        id: 'p_chat',
        file_path: 'prompts/01_chat.md',
        type: 'chat',
        name: 'Chat History',
        range_start: 0,
        range_end: 'end',
        text: '',
      },
      {
        id: 'p_cache',
        file_path: 'prompts/02_cache.md',
        type: 'cache',
        name: 'Cache Point',
        cache_role: 'system',
        text: '',
      },
    ],
    assets: [],
  };
}

function makeCharxDoc(overrides: Partial<WorkspaceDocument> = {}): WorkspaceDocument {
  return {
    workspace_dir: 'C:/work/bot',
    kind: 'charx',
    manifest: { name: 'Bot', tags: [] },
    description: 'base desc',
    first_message: 'base hello',
    global_note: '',
    creator_notes: '',
    example_message: '',
    variables: '',
    toggles: '',
    background_html: '',
    greetings: [],
    lorebook: [],
    lua_triggers: [],
    regex_scripts: [],
    trigger_scripts: [],
    prompts: [],
    assets: [],
    ...overrides,
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.clearAllMocks();
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  container.remove();
});

describe('Studio hardening UI components & hooks', () => {
  it('switches RisupStudio between toggles and prompts without Rules-of-Hooks crash and renders chat/cache fields', async () => {
    const doc = makeRisupDoc();
    const onChange = vi.fn();
    const onJumpFile = vi.fn();

    await act(async () => {
      root.render(
        <RisupStudio doc={doc} mode="toggles" onChange={onChange} onJumpFile={onJumpFile} />,
      );
    });
    expect(container.textContent).toContain('커스텀 토글 및 기본 변수');

    await act(async () => {
      root.render(
        <RisupStudio doc={doc} mode="prompts" onChange={onChange} onJumpFile={onJumpFile} />,
      );
    });
    expect(container.querySelector('#pr-range-start')).not.toBeNull();
    expect(container.querySelector('#pr-range-end')).not.toBeNull();

    await act(async () => {
      root.render(
        <RisupStudio doc={doc} mode="toggles" onChange={onChange} onJumpFile={onJumpFile} />,
      );
    });
    expect(container.textContent).toContain('커스텀 토글 및 기본 변수');
  });

  it('ErrorBoundary catches render errors and recovers on resetKey change', async () => {
    const errSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
    function Bomb({ explode }: { explode: boolean }) {
      if (explode) throw new Error('boom-test');
      return <div>healthy-child</div>;
    }

    await act(async () => {
      root.render(
        <ErrorBoundary resetKey="a">
          <Bomb explode />
        </ErrorBoundary>,
      );
    });
    expect(container.textContent).toContain('boom-test');

    await act(async () => {
      root.render(
        <ErrorBoundary resetKey="b">
          <Bomb explode={false} />
        </ErrorBoundary>,
      );
    });
    expect(container.textContent).toContain('healthy-child');
    errSpy.mockRestore();
  });

  it('Escape closes open Select inside Modal before closing the Modal itself', async () => {
    const onClose = vi.fn();
    await act(async () => {
      root.render(
        <Modal title="테스트 모달" onClose={onClose}>
          <Select
            ariaLabel="테스트 셀렉트"
            value="a"
            options={[
              { value: 'a', label: '옵션 A' },
              { value: 'b', label: '옵션 B' },
            ]}
            onChange={() => {}}
          />
        </Modal>,
      );
    });

    const trigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="테스트 셀렉트"]',
    );
    expect(trigger).not.toBeNull();
    await act(async () => {
      trigger?.click();
    });
    expect(document.body.querySelector('.select-popover')).not.toBeNull();

    // First Escape closes only the Select popover
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }),
      );
    });
    expect(document.body.querySelector('.select-popover')).toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    // Second Escape closes the Modal
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }),
      );
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('ConflictModal shows truncation notice on huge diffs', async () => {
    const big = Array.from({ length: 450 }, (_, i) => `line ${i}`).join('\n');
    const conflicts: SaveConflict[] = [
      {
        path: 'description.md',
        baseline: big,
        ours: `${big}\nours`,
        disk: `${big}\ndisk`,
        disk_deleted: false,
        ours_deleted: false,
      },
    ];
    await act(async () => {
      root.render(
        <ConflictModal
          conflicts={conflicts}
          busy={false}
          onKeepOurs={async () => {}}
          onAcceptDisk={async () => {}}
          onClose={() => {}}
        />,
      );
    });
    expect(container.textContent).toContain('앞부분(각 120줄)만 요약 표시');
  });

  it('useWorkspaceSession passes skipBaselinePaths on external reload and preserves unrelated edits on resolveAcceptDisk', async () => {
    const baseDoc = makeCharxDoc();
    const diskExternal = makeCharxDoc({ first_message: 'agent edited hello' });
    apiMocks.loadWorkspace.mockResolvedValue(baseDoc);
    apiMocks.reloadWorkspacePaths.mockResolvedValue(diskExternal);
    apiMocks.patchWorkspace.mockResolvedValue({
      ok: false,
      written: [],
      deleted: [],
      conflicts: [
        {
          path: 'first-message.md',
          baseline: 'base hello',
          ours: 'gui hello',
          disk: 'agent edited hello',
          disk_deleted: false,
          ours_deleted: false,
        },
      ],
      resolved_paths: [],
    });

    const sessionRef: { current: ReturnType<typeof useWorkspaceSession> | null } = {
      current: null,
    };
    const getSession = () => {
      if (!sessionRef.current) throw new Error('useWorkspaceSession not mounted');
      return sessionRef.current;
    };
    function Harness() {
      const s = useWorkspaceSession({
        showToast: () => {},
        showNotice: () => {},
        clearError: () => {},
      });
      useEffect(() => {
        sessionRef.current = s;
      });
      sessionRef.current = s;
      return <div data-save-state={s.saveState}>{s.doc?.description ?? ''}</div>;
    }

    await act(async () => {
      root.render(<Harness />);
    });

    await act(async () => {
      await getSession().openWorkspaceDir('C:/work/bot');
    });

    // User edits BOTH description.md and first-message.md before debounce fires
    await act(async () => {
      getSession().mutateDoc((p) => ({
        ...p,
        description: 'gui unsaved desc',
        first_message: 'gui hello',
      }));
    });

    // External watcher fires on first-message.md
    await act(async () => {
      apiMocks.externalChangeHandler?.('C:/work/bot', ['first-message.md']);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(apiMocks.reloadWorkspacePaths).toHaveBeenCalledWith(
      'C:/work/bot',
      ['first-message.md'],
      undefined,
      ['description.md', 'first-message.md'],
    );
    expect(getSession().conflicts).toHaveLength(1);
    expect(getSession().saveState).toBe('conflict');

    // Now accept disk ONLY for first-message.md; description.md edit must survive!
    apiMocks.patchWorkspace.mockResolvedValue({
      ok: true,
      written: ['description.md'],
      deleted: [],
      conflicts: [],
      resolved_paths: [],
    });
    await act(async () => {
      await getSession().resolveAcceptDisk(['first-message.md']);
    });

    expect(getSession().doc?.first_message).toBe('agent edited hello');
    expect(getSession().doc?.description).toBe('gui unsaved desc');
    expect(getSession().conflicts).toHaveLength(0);
  });
});
