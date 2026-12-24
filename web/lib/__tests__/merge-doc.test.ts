import { describe, expect, it } from 'vitest';
import { ROOT_FIELD_KEYS, type RootTextFieldKey } from '../doc-diff';
import { mergeAcceptedDiskPaths, mergeExternalWorkspace } from '../merge-doc';
import type { LorebookItem, RootTextField, WorkspaceDocument } from '../types';

function makeDoc(overrides: Partial<WorkspaceDocument> = {}): WorkspaceDocument {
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
    variables: 'hp=100\n',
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

function makeLore(id: string, content: string): LorebookItem {
  return {
    id,
    file_path: `lorebook/${id}.md`,
    comment: id,
    keys: id,
    secondary_keys: '',
    insert_order: 100,
    always_active: false,
    selective: false,
    use_regex: false,
    mode: 'normal',
    position: 'before_char',
    depth: 0,
    probability: 100,
    content,
  };
}

describe('mergeExternalWorkspace', () => {
  it('takes disk edits for untouched fields while keeping local unsaved edits', () => {
    const base = makeDoc({ lorebook: [makeLore('a', 'base A'), makeLore('b', 'base B')] });
    const current = makeDoc({
      first_message: 'gui edited hello',
      lorebook: [makeLore('a', 'gui A'), makeLore('b', 'base B')],
    });
    const disk = makeDoc({
      description: 'agent updated desc',
      lorebook: [makeLore('a', 'base A'), makeLore('b', 'agent B'), makeLore('c', 'agent new C')],
    });

    const res = mergeExternalWorkspace(base, current, disk);
    expect(res.conflicts).toEqual([]);
    expect(res.merged.first_message).toBe('gui edited hello');
    expect(res.merged.description).toBe('agent updated desc');
    expect(res.merged.lorebook.map((l) => [l.id, l.content])).toEqual([
      ['a', 'gui A'],
      ['b', 'agent B'],
      ['c', 'agent new C'],
    ]);
    expect(res.updatedLabels).toContain('설명');
    expect(res.updatedLabels).toContain('로어북');
  });

  it('reports conflicts when both GUI and disk edit the same field differently', () => {
    const base = makeDoc({ lorebook: [makeLore('a', 'base A')] });
    const current = makeDoc({
      first_message: 'gui hello',
      lorebook: [makeLore('a', 'gui A')],
    });
    const disk = makeDoc({
      first_message: 'agent hello',
      lorebook: [makeLore('a', 'agent A')],
    });

    const res = mergeExternalWorkspace(base, current, disk);
    expect(res.merged.first_message).toBe('gui hello');
    expect(res.merged.lorebook[0].content).toBe('gui A');
    expect(res.conflicts).toContain('첫 메시지');
    expect(res.conflicts).toContain('로어북 (a)');
  });

  it('removes untouched items deleted on disk and falls back to disk when base is null', () => {
    const base = makeDoc({ lorebook: [makeLore('a', 'A'), makeLore('b', 'B')] });
    const current = makeDoc({ lorebook: [makeLore('a', 'edited A'), makeLore('b', 'B')] });
    const disk = makeDoc({ lorebook: [makeLore('a', 'A')] });

    const res = mergeExternalWorkspace(base, current, disk);
    expect(res.merged.lorebook.map((l) => l.id)).toEqual(['a']);
    expect(res.merged.lorebook[0].content).toBe('edited A');

    const noBase = mergeExternalWorkspace(null, current, disk);
    expect(noBase.merged).toBe(disk);
    expect(noBase.updatedLabels).toEqual(['전체']);
  });

  it('merges disk edits and reports conflicts for every RootTextField variant', () => {
    for (const [field, key] of Object.entries(ROOT_FIELD_KEYS) as Array<
      [RootTextField, RootTextFieldKey]
    >) {
      const base = makeDoc({ [key]: `base_${field}` });
      const untouchedCurrent = makeDoc({ [key]: `base_${field}` });
      const diskChanged = makeDoc({ [key]: `disk_${field}` });

      const cleanMerge = mergeExternalWorkspace(base, untouchedCurrent, diskChanged);
      expect(cleanMerge.conflicts).toEqual([]);
      expect(cleanMerge.merged[key]).toBe(`disk_${field}`);
      expect(cleanMerge.updatedLabels.length).toBeGreaterThan(0);

      const guiChanged = makeDoc({ [key]: `gui_${field}` });
      const conflictMerge = mergeExternalWorkspace(base, guiChanged, diskChanged);
      expect(conflictMerge.merged[key]).toBe(`gui_${field}`);
      expect(conflictMerge.conflicts.length).toBe(1);
    }
  });
});

describe('mergeAcceptedDiskPaths', () => {
  it('replaces only accepted conflict paths without wiping unrelated unsaved edits', () => {
    const current = makeDoc({
      description: 'unsaved local desc',
      first_message: 'local conflicted greeting',
      lorebook: [makeLore('a', 'local conflicted A'), makeLore('b', 'unsaved local B')],
    });
    const disk = makeDoc({
      description: 'disk old desc',
      first_message: 'disk greeting',
      lorebook: [makeLore('a', 'disk A'), makeLore('b', 'disk old B')],
    });

    const partial = mergeAcceptedDiskPaths(current, disk, ['lorebook/a.md']);
    expect(partial.description).toBe('unsaved local desc');
    expect(partial.first_message).toBe('local conflicted greeting');
    expect(partial.lorebook.map((l) => [l.id, l.content])).toEqual([
      ['a', 'disk A'],
      ['b', 'unsaved local B'],
    ]);
  });

  it('restores locally deleted items and drops disk-deleted items when accepted', () => {
    const current = makeDoc({ lorebook: [makeLore('a', 'local A')] });
    const disk = makeDoc({ lorebook: [makeLore('b', 'disk B')] });

    const next = mergeAcceptedDiskPaths(current, disk, ['lorebook/a.md', 'lorebook/b.md']);
    expect(next.lorebook.map((l) => [l.id, l.content])).toEqual([['b', 'disk B']]);
  });

  it('merges onboarding changes and accepted disk paths at 3-file granularity', () => {
    const baseOb = {
      enabled: true,
      mode: 'form',
      title: 'Base',
      description: '',
      questions: [],
      html: '<div>base</div>',
      full_custom_html: false,
      floating_button: true,
      floating_button_html: '<button>base</button>',
    };
    const base = makeDoc({ onboarding: baseOb });
    const current = makeDoc({
      onboarding: { ...baseOb, title: 'GUI Title' },
    });
    const disk = makeDoc({
      onboarding: {
        ...baseOb,
        html: '<div>disk html</div>',
        floating_button_html: '<button>disk fab</button>',
      },
    });

    const merged = mergeExternalWorkspace(base, current, disk);
    expect(merged.conflicts).toEqual([]);
    expect(merged.merged.onboarding?.title).toBe('GUI Title');
    expect(merged.merged.onboarding?.html).toBe('<div>disk html</div>');
    expect(merged.merged.onboarding?.floating_button_html).toBe('<button>disk fab</button>');
    expect(merged.updatedLabels).toContain('온보딩 HTML');
    expect(merged.updatedLabels).toContain('온보딩 플로팅 버튼');

    const conflictDisk = makeDoc({
      onboarding: { ...baseOb, title: 'Disk Title', html: '<div>disk html</div>' },
    });
    const conflicted = mergeExternalWorkspace(base, current, conflictDisk);
    expect(conflicted.conflicts).toEqual(['온보딩 설정']);
    expect(conflicted.merged.onboarding?.title).toBe('GUI Title');
    expect(conflicted.merged.onboarding?.html).toBe('<div>disk html</div>');

    const acceptedHtmlOnly = mergeAcceptedDiskPaths(current, conflictDisk, [
      'onboarding/index.html',
    ]);
    expect(acceptedHtmlOnly.onboarding?.title).toBe('GUI Title');
    expect(acceptedHtmlOnly.onboarding?.html).toBe('<div>disk html</div>');

    const acceptedRemoval = mergeAcceptedDiskPaths(current, makeDoc({ onboarding: undefined }), [
      'onboarding/config.yaml',
    ]);
    expect(acceptedRemoval.onboarding).toBeUndefined();
  });
});
