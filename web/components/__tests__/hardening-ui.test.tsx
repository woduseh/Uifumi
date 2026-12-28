// @vitest-environment jsdom
import { act, useState } from 'react';
import { type Root, createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  DiagnosisReport,
  PatchWorkspaceResponse,
  SaveConflict,
  WorkspaceDocument,
} from '../../lib/types';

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
  packWorkspace: vi.fn(),
  pushToUimori: vi.fn(),
  listUimoriLibrary: vi.fn(),
  getUimoriLink: vi.fn(),
  isTauriRuntime: vi.fn(() => false),
  onCloseRequested: vi.fn(),
  destroy: vi.fn(),
  diagnoseWorkspace: vi.fn(),
  subscribeExternalChanges: vi.fn(),
  externalChangeHandler: null as null | ((dir: string, paths?: string[]) => void),
}));

vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    onCloseRequested: apiMocks.onCloseRequested,
    destroy: apiMocks.destroy,
  }),
}));

vi.mock('../../lib/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../lib/api')>();
  return {
    ...actual,
    loadWorkspace: apiMocks.loadWorkspace,
    closeWorkspaceSession: apiMocks.closeWorkspaceSession,
    reloadWorkspacePaths: apiMocks.reloadWorkspacePaths,
    patchWorkspace: apiMocks.patchWorkspace,
    packWorkspace: apiMocks.packWorkspace,
    pushToUimori: apiMocks.pushToUimori,
    listUimoriLibrary: apiMocks.listUimoriLibrary,
    getUimoriLink: apiMocks.getUimoriLink,
    isTauriRuntime: apiMocks.isTauriRuntime,
    diagnoseWorkspace: apiMocks.diagnoseWorkspace,
    subscribeExternalChanges: vi.fn((cb: (dir: string, paths?: string[]) => void) => {
      apiMocks.externalChangeHandler = cb;
      return Promise.resolve(() => {
        if (apiMocks.externalChangeHandler === cb) apiMocks.externalChangeHandler = null;
      });
    }),
  };
});

import { useItemSelection } from '../../hooks/useItemSelection';
import { useUimoriSync } from '../../hooks/useUimoriSync';
import { useWorkspaceSession } from '../../hooks/useWorkspaceSession';
import { recordConfirmedServerDoc } from '../../lib/api';
import { CharacterOnboardingStudio } from '../CharacterOnboardingStudio';
import { ConflictModal } from '../ConflictModal';
import { DraftListInput } from '../DraftListInput';
import { ErrorBoundary } from '../ErrorBoundary';
import { Modal } from '../Modal';
import { RisupStudio } from '../RisupStudio';
import { Select } from '../Select';
import { UimoriModal } from '../UimoriModal';
import { UimoriPullForm } from '../UimoriPullForm';
import { UimoriPushNotice } from '../UimoriPushNotice';

function makeRisupDoc(): WorkspaceDocument {
  return {
    workspace_dir: 'C:/work/preset',
    kind: 'risup',
    manifest: { name: 'TestPreset', tags: [] },
    description: 'main prompt',
    first_message: 'jb',
    scenario: '',
    personality: '',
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
    scenario: '',
    personality: '',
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
  apiMocks.diagnoseWorkspace.mockReset().mockResolvedValue({
    ok: true,
    error_count: 0,
    warning_count: 0,
    findings: [],
    var_references: {},
  });
});

afterEach(async () => {
  await act(async () => {
    root.unmount();
  });
  container.remove();
  vi.useRealTimers();
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const saved: PatchWorkspaceResponse = {
  ok: true,
  written: ['description.md'],
  deleted: [],
  conflicts: [],
  resolved_paths: [],
};

const descriptionConflict: SaveConflict = {
  path: 'description.md',
  baseline: 'base desc',
  ours: 'local draft',
  disk: 'external draft',
  disk_deleted: false,
  ours_deleted: false,
};

async function openStudio() {
  const base = makeCharxDoc();
  const notices = { showToast: vi.fn(), showNotice: vi.fn(), clearError: vi.fn() };
  const session: {
    current?: ReturnType<typeof useWorkspaceSession>;
    link?: ReturnType<typeof useUimoriSync>;
  } = {};
  function Harness() {
    const s = useWorkspaceSession({
      ...notices,
      onWorkspaceClosed: () => session.link?.resetUimoriLink(),
      onAfterSave: (dir) => session.link?.scheduleLiveLinkSync(dir),
    });
    session.current = s;
    session.link = useUimoriSync({ ...notices, setBusy: s.setBusy });
    const { pushNotice, setPushNotice } = session.link;
    return (
      <div data-save-state={s.saveState}>
        {s.doc?.description ?? ''}
        {pushNotice && (
          <UimoriPushNotice result={pushNotice} onDismiss={() => setPushNotice(null)} />
        )}
      </div>
    );
  }
  apiMocks.loadWorkspace.mockReset().mockImplementation(async (dir: string) => {
    const doc = dir === base.workspace_dir ? base : makeCharxDoc({ workspace_dir: dir });
    recordConfirmedServerDoc(doc);
    return doc;
  });
  apiMocks.patchWorkspace.mockReset().mockResolvedValue(saved);
  apiMocks.packWorkspace.mockReset().mockResolvedValue({ byte_size: 104 });
  apiMocks.pushToUimori.mockReset().mockResolvedValue({ title: 'Bot', synced_in_place: true });
  apiMocks.getUimoriLink
    .mockReset()
    .mockResolvedValue({ base_url: 'http://127.0.0.1:4310/', target_id: 'id' });
  await act(async () => root.render(<Harness />));
  const getSession = () => {
    if (!session.current) throw new Error('useWorkspaceSession not mounted');
    return session.current;
  };
  const getLink = () => {
    if (!session.link) throw new Error('useUimoriSync not mounted');
    return session.link;
  };
  await act(async () => {
    await getSession().openWorkspaceDir(base.workspace_dir);
  });
  const edit = async (description: string) => {
    await act(async () => getSession().mutateDoc((p) => ({ ...p, description })));
  };
  return { getSession, getLink, edit, dir: base.workspace_dir, ...notices };
}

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

  it('keeps the selected prompt after an external reorder', async () => {
    const doc = makeRisupDoc();
    const render = (next: WorkspaceDocument) =>
      act(async () =>
        root.render(
          <RisupStudio doc={next} mode="prompts" onChange={vi.fn()} onJumpFile={vi.fn()} />,
        ),
      );
    await render(doc);
    await act(async () => {
      container.querySelectorAll<HTMLButtonElement>('.list-item-main')[1].click();
    });
    expect(container.querySelector('.list-item.selected')?.textContent).toContain('Cache Point');
    await render({
      ...doc,
      prompts: [...doc.prompts]
        .reverse()
        .map((item, idx) => ({ ...item, id: doc.prompts[idx].id })),
    });
    expect(container.querySelector('.list-item.selected')?.textContent).toContain('Cache Point');
  });

  it('distinguishes files sharing an ID and keeps a new editor mounted on path assignment', async () => {
    const a = { id: 'entry', file_path: 'lorebook/a/entry.md' };
    const b = { id: 'entry', file_path: 'lorebook/b/entry.md' };
    const added = { id: 'new', file_path: '' };
    function Harness({ items }: { items: (typeof a)[] }) {
      const [index, select, editorKey] = useItemSelection(items, () => items[0]);
      return (
        <>
          <output>{items[index]?.file_path ?? 'none'}</output>
          <input key={editorKey} />
          {items.map((item) => (
            <button type="button" key={item.file_path || item.id} onClick={() => select(item)} />
          ))}
        </>
      );
    }
    const render = (items: (typeof a)[]) => act(async () => root.render(<Harness items={items} />));
    const selectSecond = () => act(async () => container.querySelectorAll('button')[1].click());
    await render([a, b]);
    await selectSecond();
    expect(container.textContent).toBe(b.file_path);
    await render([a]);
    expect(container.textContent).toBe('none');
    await render([a, added]);
    await selectSecond();
    const editor = container.querySelector('input');
    await render([a, { ...added, file_path: 'lorebook/new.md' }]);
    await selectSecond();
    expect(container.textContent).toBe('lorebook/new.md');
    expect(container.querySelector('input')).toBe(editor);
  });

  it('publishes list drafts before blur and never re-commits stale values after an external edit', async () => {
    const onCommit = vi.fn();
    function Harness({ external }: { external?: string[] }) {
      const [values, setValues] = useState(['A']);
      return (
        <DraftListInput
          values={external ?? values}
          onCommit={(list) => {
            onCommit(list);
            setValues(list);
          }}
        />
      );
    }
    await act(async () => root.render(<Harness />));
    const input = container.querySelector('input');
    if (!input) throw new Error('Missing draft input');
    await act(async () => {
      input.focus();
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set?.call(
        input,
        'A, 새 태그, ',
      );
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(onCommit).toHaveBeenCalledExactlyOnceWith(['A', '새 태그']);
    expect(input.value).toBe('A, 새 태그, ');
    await act(async () => root.render(<Harness external={['external']} />));
    await act(async () => input.blur());
    expect(input.value).toBe('external');
    expect(onCommit).toHaveBeenCalledTimes(1);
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

  it('ignores out-of-order diagnosis responses after edits, saves and external changes', async () => {
    const initial = deferred<DiagnosisReport>();
    const savedReport = deferred<DiagnosisReport>();
    const report = (warning_count: number): DiagnosisReport => ({
      ok: true,
      error_count: 0,
      warning_count,
      findings: [],
      var_references: {},
    });
    apiMocks.diagnoseWorkspace
      .mockReturnValueOnce(initial.promise)
      .mockReturnValueOnce(savedReport.promise)
      .mockResolvedValueOnce(report(3));
    const { getSession, edit, dir } = await openStudio();
    await edit('my draft');
    await act(async () => initial.resolve(report(1)));
    expect(getSession().diagnosis).toBeNull();
    await act(async () => {
      await getSession().flushSave();
      apiMocks.reloadWorkspacePaths.mockResolvedValueOnce(
        makeCharxDoc({ description: 'my draft', first_message: 'agent change' }),
      );
      apiMocks.externalChangeHandler?.(dir, ['first-message.md']);
    });
    expect(getSession().diagnosis?.warning_count).toBe(3);
    await act(async () => savedReport.resolve(report(2)));
    expect(getSession().diagnosis?.warning_count).toBe(3);
    expect(getSession().doc?.first_message).toBe('agent change');
  });

  it('keeps the newest diagnosis when two requests inspect the same document', async () => {
    const { getSession, dir } = await openStudio();
    const first = deferred<DiagnosisReport>();
    const report = getSession().diagnosis as DiagnosisReport;
    apiMocks.diagnoseWorkspace
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce({ ...report, warning_count: 2 });
    await act(async () => {
      void getSession().refreshDiagnosis(dir, getSession().doc ?? undefined);
      await getSession().refreshDiagnosis(dir, getSession().doc ?? undefined);
      first.resolve({ ...report, warning_count: 1 });
    });
    expect(getSession().diagnosis?.warning_count).toBe(2);
  });

  it('does not overwrite an external change when typing starts during reload', async () => {
    const { getSession, edit, dir } = await openStudio();
    const reload = deferred<WorkspaceDocument>();
    apiMocks.reloadWorkspacePaths.mockReturnValueOnce(reload.promise);
    apiMocks.patchWorkspace.mockImplementation(async (_dir, _patches, _save, guards) =>
      guards?.conflictPaths.includes('description.md') && !guards.forcePaths?.length
        ? { ...saved, ok: false, written: [], conflicts: [descriptionConflict] }
        : saved,
    );
    await act(async () => apiMocks.externalChangeHandler?.(dir, ['description.md']));
    expect(apiMocks.reloadWorkspacePaths).toHaveBeenCalledWith(
      dir,
      ['description.md'],
      undefined,
      [],
    );
    await edit('local draft');
    await act(async () => reload.resolve(makeCharxDoc({ description: 'external draft' })));
    expect(getSession().doc?.description).toBe('local draft');
    expect(getSession().saveState).toBe('conflict');
    expect(getSession().conflicts).toEqual([descriptionConflict]);
    await act(async () => {
      expect(await getSession().flushSave(true)).toBe(false);
    });
    await act(async () => getSession().resolveKeepOurs(['description.md']));
    expect(apiMocks.patchWorkspace).toHaveBeenLastCalledWith(dir, [], true, {
      conflictPaths: ['description.md'],
      forcePaths: ['description.md'],
      expectedDisk: { 'description.md': 'external draft' },
    });
    expect(getSession().saveState).toBe('saved');
  });

  it('continues saving a draft typed during an unrelated external reload', async () => {
    const { getSession, edit, dir } = await openStudio();
    const reload = deferred<WorkspaceDocument>();
    apiMocks.reloadWorkspacePaths.mockReturnValueOnce(reload.promise);
    await act(async () => apiMocks.externalChangeHandler?.(dir, ['first-message.md']));
    await edit('local draft');
    await act(async () => {
      reload.resolve(makeCharxDoc({ first_message: 'external greeting' }));
      expect(await getSession().flushSave()).toBe(true);
    });
    expect(getSession().doc?.first_message).toBe('external greeting');
    expect(getSession().doc?.description).toBe('local draft');
    expect(apiMocks.patchWorkspace).toHaveBeenCalledExactlyOnceWith(
      dir,
      [{ op: 'set_root_field', field: 'description', value: 'local draft' }],
      true,
      undefined,
    );
  });

  it('keeps a pending draft protected across unrelated and repeated external changes', async () => {
    const { getSession, edit, dir } = await openStudio();
    apiMocks.patchWorkspace.mockResolvedValue({
      ...saved,
      ok: false,
      written: [],
      conflicts: [descriptionConflict],
    });
    await edit('local draft');
    await act(async () => {
      expect(await getSession().flushSave()).toBe(false);
    });
    // A partial reload starts from the server's buffered document, including
    // unresolved local content for files omitted from changedPaths.
    apiMocks.reloadWorkspacePaths
      .mockResolvedValueOnce(makeCharxDoc({ description: 'local draft', first_message: 'new B' }))
      .mockResolvedValueOnce(makeCharxDoc({ description: 'new A', first_message: 'new B' }));
    await act(async () => apiMocks.externalChangeHandler?.(dir, ['first-message.md']));
    await act(async () => apiMocks.externalChangeHandler?.(dir, ['description.md']));
    expect(apiMocks.reloadWorkspacePaths).toHaveBeenLastCalledWith(
      dir,
      ['description.md'],
      undefined,
      ['description.md'],
    );
    expect(getSession().doc?.description).toBe('local draft');
    expect(getSession().doc?.first_message).toBe('new B');
    expect(getSession().saveState).toBe('conflict');
  });

  it('does not treat a buffered earlier draft as a new external edit to the same file', async () => {
    const { getSession, dir } = await openStudio();
    apiMocks.patchWorkspace.mockResolvedValue({
      ...saved,
      ok: false,
      written: [],
      conflicts: [descriptionConflict],
    });
    const buffered = makeCharxDoc({ description: 'local draft', first_message: 'draft one' });
    await act(async () => {
      getSession().mutateDoc(() => buffered);
      expect(await getSession().flushSave()).toBe(false);
      getSession().mutateDoc((doc) => ({ ...doc, first_message: 'draft two' }));
    });
    apiMocks.reloadWorkspacePaths.mockResolvedValueOnce({ ...buffered, scenario: 'external' });
    await act(async () => apiMocks.externalChangeHandler?.(dir, ['scenario.md']));
    expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(1);
    expect(getSession().doc?.first_message).toBe('draft two');
    expect(getSession().doc?.scenario).toBe('external');
    expect(getSession().conflicts).toEqual([descriptionConflict]);
  });

  it.each(['unchanged', 'edited'])(
    'accepts greeting titles from disk without overwriting the %s body',
    async (body) => {
      const { getSession, dir } = await openStudio();
      const item = { id: 'g1', file_path: 'greetings/one.md', title: 'Base', content: 'unchanged' };
      const base = makeCharxDoc({ greetings: [item] });
      const external = { ...base, greetings: [{ ...item, title: 'External' }] };
      const order = 'greetings/_order.yaml';
      await act(async () => getSession().syncBackendDocument(base));
      await act(async () => {
        getSession().mutateDoc((doc) => ({
          ...doc,
          greetings: [{ ...item, title: 'Local', content: body }],
        }));
      });
      apiMocks.reloadWorkspacePaths.mockResolvedValue(external);
      apiMocks.patchWorkspace.mockResolvedValueOnce({
        ...saved,
        ok: false,
        written: [],
        conflicts: [{ ...descriptionConflict, path: order }],
      });
      await act(async () => apiMocks.externalChangeHandler?.(dir, [order]));
      expect(getSession().saveState).toBe('conflict');
      await act(async () => getSession().resolveAcceptDisk([order]));
      expect(getSession().doc?.greetings).toEqual([{ ...item, title: 'External', content: body }]);
      expect(getSession().saveState).toBe('saved');
      expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(body === 'edited' ? 2 : 1);
      if (body === 'edited') {
        expect(apiMocks.patchWorkspace.mock.calls[1][1]).toEqual([
          {
            op: 'upsert_greeting',
            index: 0,
            item: { ...item, title: 'External', content: body },
          },
        ]);
      }
    },
  );

  it('compares the latest draft when a delayed save reports a conflict', async () => {
    const { getSession, edit } = await openStudio();
    const first = deferred<PatchWorkspaceResponse>();
    const conflict = { ...saved, ok: false, written: [], conflicts: [descriptionConflict] };
    apiMocks.patchWorkspace.mockReturnValueOnce(first.promise).mockResolvedValueOnce({
      ...conflict,
      conflicts: [{ ...descriptionConflict, ours: 'latest' }],
    });
    await edit('local draft');
    let saving: Promise<boolean>;
    await act(async () => {
      saving = getSession().flushSave();
    });
    await edit('latest');
    await act(async () => {
      first.resolve(conflict);
      expect(await saving).toBe(false);
    });
    expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(2);
    expect(getSession().conflicts[0].ours).toBe('latest');
    expect(getSession().doc?.description).toBe('latest');
  });

  it.each(['resolveKeepOurs', 'resolveAcceptDisk'] as const)(
    '%s never applies a choice to a version that arrived while reviewing the diff',
    async (action) => {
      const { getSession, edit, dir, showToast } = await openStudio();
      const newer = { ...descriptionConflict, disk: 'second external edit' };
      const conflict = { ...saved, ok: false, written: [], conflicts: [descriptionConflict] };
      apiMocks.patchWorkspace.mockResolvedValueOnce(conflict).mockResolvedValueOnce({
        ...conflict,
        conflicts: [newer],
      });
      await edit(descriptionConflict.ours);
      await act(async () => {
        await getSession().flushSave();
        await getSession().reviewConflicts();
      });
      apiMocks.reloadWorkspacePaths.mockResolvedValue(makeCharxDoc({ description: newer.disk }));
      await act(async () => apiMocks.externalChangeHandler?.(dir, [newer.path]));
      expect(getSession().conflicts).toEqual([newer]);
      expect(getSession().conflictReview).toEqual([descriptionConflict]);

      await act(async () => getSession()[action]([newer.path]));
      expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(2);
      expect(apiMocks.reloadWorkspacePaths).toHaveBeenCalledTimes(1);
      expect(getSession().saveState).toBe('conflict');
      expect(getSession().doc?.description).toBe(descriptionConflict.ours);
      expect(getSession().conflictReview).toEqual([newer]);
      expect(showToast).toHaveBeenLastCalledWith(expect.stringContaining('최신 내용'));

      await act(async () => getSession()[action]([newer.path]));
      expect(getSession().saveState).toBe('saved');
      expect(getSession().conflictReview).toBeNull();
      if (action === 'resolveKeepOurs') {
        expect(apiMocks.patchWorkspace.mock.lastCall?.[3].expectedDisk).toEqual({
          'description.md': newer.disk,
        });
      } else {
        expect(getSession().doc?.description).toBe(newer.disk);
      }
    },
  );

  it('protects input made while a disk acceptance is still in flight', async () => {
    const { getSession, edit } = await openStudio();
    const conflict = { ...saved, ok: false, written: [], conflicts: [descriptionConflict] };
    apiMocks.patchWorkspace.mockResolvedValueOnce(conflict).mockResolvedValueOnce({
      ...conflict,
      conflicts: [{ ...descriptionConflict, ours: 'newer local draft' }],
    });
    await edit('local draft');
    await act(async () => {
      expect(await getSession().flushSave()).toBe(false);
    });
    const reload = deferred<WorkspaceDocument>();
    apiMocks.reloadWorkspacePaths.mockReturnValueOnce(reload.promise);
    let accepting: Promise<void>;
    await act(async () => {
      accepting = getSession().resolveAcceptDisk(['description.md']);
    });
    await edit('newer local draft');
    await act(async () => {
      reload.resolve(makeCharxDoc({ description: 'external draft' }));
      await accepting;
    });
    expect(getSession().saveState).toBe('conflict');
    expect(getSession().doc?.description).toBe('newer local draft');
    expect(getSession().conflicts[0].ours).toBe('newer local draft');
    expect(apiMocks.patchWorkspace.mock.calls[1][3].conflictPaths).toEqual(['description.md']);
  });

  it('useWorkspaceSession passes skipBaselinePaths on external reload and preserves unrelated edits on resolveAcceptDisk', async () => {
    const { getSession } = await openStudio();
    const diskExternal = makeCharxDoc({ first_message: 'agent edited hello' });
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

  it.each(['close', 'switch', 'pack', 'push'])(
    '%s waits for the last edit made during a save',
    async (action) => {
      const { getSession, getLink, edit, dir } = await openStudio();
      const first = deferred<PatchWorkspaceResponse>();
      const last = deferred<PatchWorkspaceResponse>();
      apiMocks.patchWorkspace.mockReturnValueOnce(first.promise).mockReturnValueOnce(last.promise);
      await edit('first');
      let pending: Promise<unknown>;
      await act(async () => {
        const s = getSession();
        if (action === 'close') pending = s.closeWorkspace();
        if (action === 'switch') pending = s.openWorkspaceDir('C:/work/new');
        if (action === 'pack') pending = s.runPack();
        if (action === 'push') pending = getLink().runPushToUimori(s.doc, s.flushSave);
      });
      expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(1);
      await edit('second');
      await act(async () => first.resolve(saved));
      expect(apiMocks.patchWorkspace).toHaveBeenLastCalledWith(
        dir,
        [{ op: 'set_root_field', field: 'description', value: 'second' }],
        true,
        undefined,
      );
      expect(apiMocks.closeWorkspaceSession).not.toHaveBeenCalled();
      expect(apiMocks.loadWorkspace).toHaveBeenCalledTimes(1);
      expect(apiMocks.packWorkspace).not.toHaveBeenCalled();
      expect(apiMocks.pushToUimori).not.toHaveBeenCalled();
      await act(async () => {
        last.resolve(saved);
        await pending;
      });
      expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(2);
      if (action === 'close') expect(getSession().doc).toBeNull();
      if (action === 'switch') expect(getSession().doc?.workspace_dir).toBe('C:/work/new');
      if (action === 'pack') expect(apiMocks.packWorkspace).toHaveBeenCalledTimes(1);
      if (action === 'push') expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(1);
    },
  );

  it('keeps the document open when a save of the last edit fails', async () => {
    const { getSession, edit } = await openStudio();
    const first = deferred<PatchWorkspaceResponse>();
    apiMocks.patchWorkspace
      .mockReturnValueOnce(first.promise)
      .mockRejectedValueOnce(new Error('full'));
    await edit('first');
    let closing: Promise<boolean>;
    await act(async () => {
      closing = getSession().closeWorkspace();
    });
    await edit('last');
    await act(async () => {
      first.resolve(saved);
      expect(await closing).toBe(false);
    });
    expect(getSession().doc?.description).toBe('last');
    expect(getSession().saveState).toBe('dirty');
    expect(apiMocks.closeWorkspaceSession).not.toHaveBeenCalled();
  });

  it('prevents native window destruction until the newest edit is saved', async () => {
    const bound = deferred<(event: { preventDefault: () => void }) => Promise<void>>();
    apiMocks.isTauriRuntime.mockReturnValueOnce(true);
    apiMocks.onCloseRequested.mockImplementationOnce(async (handler) => {
      bound.resolve(handler);
      return () => {};
    });
    const { edit } = await openStudio();
    const close = await bound.promise;
    const first = deferred<PatchWorkspaceResponse>();
    const last = deferred<PatchWorkspaceResponse>();
    apiMocks.patchWorkspace.mockReturnValueOnce(first.promise).mockReturnValueOnce(last.promise);
    await edit('first');
    let pending: Promise<void>;
    const preventDefault = vi.fn();
    await act(async () => {
      pending = close({ preventDefault });
    });
    expect(preventDefault).toHaveBeenCalledOnce();
    await edit('last');
    await act(async () => first.resolve(saved));
    expect(apiMocks.destroy).not.toHaveBeenCalled();
    expect(apiMocks.patchWorkspace).toHaveBeenCalledTimes(2);
    await act(async () => {
      last.resolve(saved);
      await pending;
    });
    expect(apiMocks.destroy).toHaveBeenCalledOnce();
  });

  it('does not forward a conflict override to an edit made during the save', async () => {
    const { getSession, edit } = await openStudio();
    const first = deferred<PatchWorkspaceResponse>();
    apiMocks.patchWorkspace.mockReturnValueOnce(first.promise);
    await edit('override');
    let pending: Promise<boolean>;
    await act(async () => {
      pending = getSession().flushSave(true, [descriptionConflict]);
    });
    await edit('fresh');
    await act(async () => {
      first.resolve(saved);
      await pending;
    });
    expect(apiMocks.patchWorkspace.mock.calls.map((call) => call[3]?.forcePaths)).toEqual([
      ['description.md'],
      undefined,
    ]);
  });

  it('leaves the saved workspace in recents after switching to an invalid folder', async () => {
    const { getSession, edit, dir, showNotice } = await openStudio();
    await edit('preserved');
    apiMocks.loadWorkspace.mockRejectedValueOnce(new Error('invalid manifest'));
    await act(async () => {
      expect(await getSession().openWorkspaceDir('C:/work/broken')).toBe(false);
    });
    expect(apiMocks.patchWorkspace).toHaveBeenCalledWith(
      dir,
      [{ op: 'set_root_field', field: 'description', value: 'preserved' }],
      true,
      undefined,
    );
    expect(getSession().doc).toBeNull();
    expect(getSession().recent[0].workspace_dir).toBe(dir);
    expect(showNotice).toHaveBeenCalledWith('invalid manifest', true);
    apiMocks.loadWorkspace.mockResolvedValueOnce(makeCharxDoc({ description: 'preserved' }));
    await act(async () => {
      expect(await getSession().openWorkspaceDir(dir)).toBe(true);
    });
    expect(getSession().doc?.description).toBe('preserved');
  });

  it('ignores a backend document from the previous workspace after a switch', async () => {
    const { getSession } = await openStudio();
    const prior = makeCharxDoc({ description: 'late result' });
    await act(async () => {
      await getSession().openWorkspaceDir('C:/work/new');
      await getSession().syncBackendDocument(prior);
    });
    expect(getSession().doc?.workspace_dir).toBe('C:/work/new');
  });

  it('shows partial import details until dismissed, even after an automatic save', async () => {
    vi.useFakeTimers();
    const { getSession, getLink, edit } = await openStudio();
    apiMocks.pushToUimori.mockResolvedValueOnce({
      title: 'Bot',
      target_id: 'new-id',
      synced_in_place: false,
      warnings: ['미지원 항목 2건'],
      unsupported_findings: [
        { code: 'asset-invalid', message: '읽을 수 없는 이미지입니다.' },
        { code: 'future-code', message: '알 수 없는 설정입니다.' },
      ],
    });
    await act(async () => {
      await getLink().runPushToUimori(getSession().doc, getSession().flushSave);
    });
    expect(container.querySelector('output')?.textContent).toContain('등록 완료');
    expect(container.textContent).toContain('new-id');
    expect(container.textContent).toContain('미지원 항목 2건');
    const details = container.querySelector('details');
    expect(details?.open).toBe(false);
    await act(async () => details?.querySelector('summary')?.click());
    expect(details?.open).toBe(true);
    expect(details?.textContent).toContain('읽을 수 없는 이미지입니다.');
    expect(details?.textContent).toContain('알 수 없는 설정입니다.');
    expect(details?.textContent).toContain('future-code');
    await act(async () => getLink().setLiveLinkEnabled(true));
    await edit('saved after the import');
    await act(async () => {
      await getSession().flushSave();
      await vi.runAllTimersAsync();
    });
    expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain('미지원 항목 2건');
    await act(async () => container.querySelector('button')?.click());
    expect(getLink().pushNotice).toBeNull();
  });

  it.each(['native', 'unknown'] as const)(
    'disables Live Link after a %s registration but allows manual rechecking',
    async (persona_sync) => {
      vi.useFakeTimers();
      const { getSession, getLink, edit, dir } = await openStudio();
      await act(async () => {
        getLink().refreshUimoriLink(dir);
        getLink().setLiveLinkEnabled(true);
      });
      const link = { base_url: 'http://127.0.0.1:4310/', target_id: 'per-1', persona_sync };
      const pushing = deferred<unknown>();
      apiMocks.pushToUimori.mockReturnValueOnce(pushing.promise);
      apiMocks.getUimoriLink.mockResolvedValueOnce(link);
      await act(async () => {
        void getLink().runPushToUimori(getSession().doc, getSession().flushSave);
      });
      await edit('queued');
      await act(async () => {
        await getSession().flushSave();
        await vi.advanceTimersByTimeAsync(500);
        pushing.resolve({ ...link, title: 'Persona', warnings: ['자동 동기화 중지'] });
        await vi.runAllTimersAsync();
      });
      expect(container.textContent).toContain('자동 동기화 중지');
      expect(getLink().liveLinkEnabled).toBe(false);
      await act(async () => getLink().setLiveLinkEnabled(true));
      expect(getLink().liveLinkEnabled).toBe(false);
      expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(1);
      apiMocks.getUimoriLink.mockResolvedValueOnce({ ...link, persona_sync: 'risu' });
      await act(async () => {
        await getLink().runPushToUimori(getSession().doc, getSession().flushSave);
      });
      expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(2);
      expect(getLink().pushNotice).toBeNull();
      await act(async () => getLink().setLiveLinkEnabled(true));
      expect(getLink().liveLinkEnabled).toBe(true);
    },
  );

  it.each(['native', 'unknown', 'risu'] as const)(
    'explains Live Link availability for a saved %s persona',
    async (persona_sync) => {
      const url = 'http://127.0.0.1:4310';
      await act(async () => {
        root.render(
          <UimoriModal
            config={{ url, accessToken: '', createChat: false }}
            link={{
              title: 'Persona',
              base_url: url,
              resource_kind: 'content',
              target_id: 'per-1',
              asset_hashes: {},
              persona_sync,
            }}
            liveLinkEnabled={false}
            busy={false}
            hasWorkspace
            onToggleLiveLink={vi.fn()}
            onSave={vi.fn()}
            onSaveAndPush={vi.fn()}
            onClose={vi.fn()}
          />,
        );
      });
      expect(container.textContent).toContain('per-1');
      expect(container.querySelector<HTMLButtonElement>('button[type=submit]')?.disabled).toBe(
        false,
      );
      const toggle = container.querySelectorAll<HTMLInputElement>('input[type=checkbox]')[1];
      expect(toggle.disabled).toBe(persona_sync !== 'risu');
      if (persona_sync === 'native') expect(container.textContent).toContain('원본 공방');
      if (persona_sync === 'unknown') expect(container.textContent).toContain('같은 ID의 형식');
    },
  );

  it('ignores a delayed link read from before the persona was registered', async () => {
    const { getSession, getLink, dir } = await openStudio();
    const oldLink = deferred<null>();
    apiMocks.getUimoriLink.mockReturnValueOnce(oldLink.promise);
    await act(async () => getLink().refreshUimoriLink(dir));
    const receipt = { target_id: 'new-persona', persona_sync: 'native', warnings: ['등록 완료'] };
    apiMocks.getUimoriLink.mockResolvedValueOnce(receipt);
    apiMocks.pushToUimori.mockResolvedValueOnce(receipt);
    await act(async () => {
      await getLink().runPushToUimori(getSession().doc, getSession().flushSave);
      oldLink.resolve(null);
    });
    expect(getLink().uimoriLink?.target_id).toBe('new-persona');
    await act(async () => {
      await getSession().closeWorkspace();
    });
    expect(getLink().pushNotice).toBeNull();
  });

  it('never pushes automatically to a different server', async () => {
    vi.useFakeTimers();
    const { getSession, getLink, edit, dir, showNotice } = await openStudio();
    apiMocks.getUimoriLink.mockResolvedValueOnce({
      base_url: 'https://elsewhere.example',
      target_id: 'id',
    });
    await act(async () => {
      getLink().refreshUimoriLink(dir);
      getLink().setLiveLinkEnabled(true);
    });
    await edit('update');
    await act(async () => {
      await getSession().flushSave();
      await vi.runAllTimersAsync();
    });
    expect(apiMocks.pushToUimori).not.toHaveBeenCalled();
    expect(getLink().liveLinkEnabled).toBe(false);
    expect(showNotice).toHaveBeenCalledWith(expect.stringContaining('서버 주소'), true);
  });

  it.each(['live', 'manual', 'manual-with-edits', 'disable', 'close'])(
    'coalesces edits and respects the current Live Link session during %s',
    async (action) => {
      vi.useFakeTimers();
      const { getSession, getLink, edit, dir } = await openStudio();
      await act(async () => {
        getLink().refreshUimoriLink(dir);
        getLink().setLiveLinkEnabled(true);
      });
      const pushing = deferred<{ title: string; synced_in_place: boolean }>();
      apiMocks.pushToUimori.mockReturnValueOnce(pushing.promise);
      await edit('first');
      await act(async () => {
        const s = getSession();
        if (action.startsWith('manual')) void getLink().runPushToUimori(s.doc, s.flushSave);
        else await s.flushSave();
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
        if (action === 'manual') {
          pushing.resolve({ title: 'Bot', synced_in_place: true });
        }
      });
      expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(1);
      if (action === 'manual') return;
      for (const text of ['second', 'third']) {
        await edit(text);
        await act(async () => {
          await getSession().flushSave();
          await vi.advanceTimersByTimeAsync(500);
        });
      }
      expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(1);
      await act(async () => {
        if (action === 'disable') getLink().setLiveLinkEnabled(false);
        if (action === 'close') await getSession().closeWorkspace();
        pushing.resolve({ title: 'Bot', synced_in_place: true });
        await vi.runAllTimersAsync();
      });
      expect(apiMocks.pushToUimori).toHaveBeenCalledTimes(
        action === 'live' || action === 'manual-with-edits' ? 2 : 1,
      );
    },
  );

  it('UimoriPullForm clarifies Risu-only scope in initial, populated, and empty-loaded states', async () => {
    const props = {
      nativeDialog: false,
      url: 'http://127.0.0.1:4310',
      token: '',
      selectedItem: null,
      pullDir: '',
      onChangeUrl: vi.fn(),
      onChangeToken: vi.fn(),
      onSelectItem: vi.fn(),
      onChangePullDir: vi.fn(),
      onBrowseDir: vi.fn(),
    };

    await act(async () => {
      root.render(<UimoriPullForm {...props} />);
    });
    expect(container.textContent).toContain('.charx/.risum/.risup');
    expect(container.textContent).toContain(
      '네이티브 콘텐츠(작품·페르소나·모듈)와 네이티브 프리셋(창작·번역)',
    );

    const loadButton = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('서재 불러오기'),
    );
    expect(loadButton).toBeDefined();

    // Empty fetch (e.g. Uimori library only contains Native Works / Native Creative Presets)
    apiMocks.listUimoriLibrary.mockResolvedValueOnce([]);
    await act(async () => {
      loadButton?.click();
      await Promise.resolve();
    });
    expect(container.textContent).toContain(
      '가져올 수 있는 Risu 항목(.charx/.risum/.risup)이 없습니다',
    );
    expect(container.textContent).toContain('resource_patch');
    expect(container.textContent).toContain('resource_save');

    // Populated fetch with Risu items still keeps the Risu-only boundary note visible
    apiMocks.listUimoriLibrary.mockResolvedValueOnce([
      {
        resource_kind: 'content',
        artifact_kind: 'charx',
        id: 'bot_1',
        revision: 2,
        title: 'RisuBot',
        subtitle: 'bot',
      },
    ]);
    await act(async () => {
      loadButton?.click();
      await Promise.resolve();
    });
    expect(container.textContent).toContain('RisuBot');
    expect(container.textContent).toContain('Risu 항목(.charx/.risum/.risup)만 표시됩니다');
    expect(container.textContent).toContain(
      '네이티브 콘텐츠(작품·페르소나·모듈)와 네이티브 프리셋(창작·번역)',
    );
  });

  it('CharacterOnboardingStudio creates, edits questions/HTML, and removes onboarding cleanly', async () => {
    let currentDoc = makeCharxDoc();
    const renderStudio = async () => {
      await act(async () => {
        root.render(
          <CharacterOnboardingStudio
            doc={currentDoc}
            onChange={(updater) => {
              currentDoc = updater(currentDoc);
            }}
            onJumpFile={vi.fn()}
          />,
        );
      });
    };

    await renderStudio();
    expect(container.textContent).toContain('아직 온보딩이 설정되지 않은 캐릭터입니다.');

    const createBtn = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('캐릭터 온보딩 만들기'),
    );
    expect(createBtn).toBeDefined();
    await act(async () => {
      createBtn?.click();
    });
    expect(currentDoc.onboarding?.enabled).toBe(true);
    expect(currentDoc.onboarding?.mode).toBe('form');

    await renderStudio();
    const addQuestionBtn = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('질문 추가'),
    );
    expect(addQuestionBtn).toBeDefined();
    await act(async () => {
      addQuestionBtn?.click();
    });
    expect(currentDoc.onboarding?.questions).toHaveLength(1);
    expect(currentDoc.onboarding?.questions[0].id).toBe('q_1');

    await renderStudio();
    const removeBtn = Array.from(container.querySelectorAll('button')).find((b) =>
      b.textContent?.includes('온보딩 제거'),
    );
    expect(removeBtn).toBeDefined();
    await act(async () => {
      removeBtn?.click();
    });
    expect(currentDoc.onboarding).toBeUndefined();
  });
});
