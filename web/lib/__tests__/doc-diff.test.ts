import { describe, expect, it } from 'vitest';
import {
  ROOT_FIELD_KEYS,
  type RootTextFieldKey,
  applyResolvedPaths,
  computeDirtyPaths,
  computeWorkspacePatches,
} from '../doc-diff';
import type { LorebookItem, RootTextField, WorkspaceDocument } from '../types';

function makeDoc(): WorkspaceDocument {
  const loreA: LorebookItem = {
    id: 'l1',
    file_path: 'lorebook/A.md',
    comment: 'A',
    keys: 'a',
    secondary_keys: '',
    insert_order: 100,
    always_active: false,
    selective: false,
    use_regex: false,
    mode: 'normal',
    position: 'before_char',
    depth: 0,
    probability: 100,
    content: 'body A',
  };
  const loreB: LorebookItem = {
    ...loreA,
    id: 'l2',
    file_path: '',
    comment: 'B',
    keys: 'b',
    content: 'body B',
  };
  return {
    workspace_dir: 'C:/work/bot',
    kind: 'charx',
    manifest: { name: 'Bot', tags: [] },
    description: 'desc',
    first_message: 'hello',
    scenario: '',
    personality: '',
    global_note: '',
    creator_notes: '',
    example_message: '',
    variables: '',
    toggles: '',
    background_html: '',
    greetings: [],
    lorebook: [loreA, loreB],
    lua_triggers: [],
    regex_scripts: [],
    trigger_scripts: [],
    prompts: [],
    assets: [],
  };
}

describe('doc-diff', () => {
  it('does not resend unchanged sections from a freshly deserialized workspace', () => {
    const previous = makeDoc();
    const next = structuredClone(previous);
    expect(computeWorkspacePatches(previous, next)).toEqual([]);
    next.lorebook[1].content = 'draft';
    expect(computeWorkspacePatches(previous, next)).toEqual([
      { op: 'upsert_lorebook_item', index: 1, item: next.lorebook[1] },
    ]);
  });

  it('emits minimal single-item upsert patch when editing one lorebook entry', () => {
    const prev = makeDoc();
    const next: WorkspaceDocument = {
      ...prev,
      lorebook: prev.lorebook.map((item, idx) =>
        idx === 1 ? { ...item, content: 'updated B' } : item,
      ),
    };

    const patches = computeWorkspacePatches(prev, next);
    expect(patches).toHaveLength(1);
    expect(patches[0].op).toBe('upsert_lorebook_item');
    if (patches[0].op === 'upsert_lorebook_item') {
      expect(patches[0].index).toBe(1);
      expect(patches[0].item.content).toBe('updated B');
    }
  });

  it('emits full array patch when length changes and applies resolved file paths', () => {
    const prev = makeDoc();
    const next: WorkspaceDocument = {
      ...prev,
      first_message: 'changed',
      lorebook: prev.lorebook.slice(0, 1),
    };

    const patches = computeWorkspacePatches(prev, next);
    expect(patches.map((p) => p.op)).toEqual(['set_root_field', 'set_lorebook']);

    const patched = applyResolvedPaths(prev, [
      { kind: 'lorebook', id: 'l2', file_path: 'lorebook/B.md' },
    ]);
    expect(patched.lorebook[1].file_path).toBe('lorebook/B.md');
    expect(patched.lorebook[0]).toBe(prev.lorebook[0]);
  });

  it('emits set_root_field patch for every RootTextField variant', () => {
    const prev = makeDoc();
    for (const [field, key] of Object.entries(ROOT_FIELD_KEYS) as Array<
      [RootTextField, RootTextFieldKey]
    >) {
      const value = `updated_${field}`;
      const next: WorkspaceDocument = { ...prev, [key]: value };
      expect(computeWorkspacePatches(prev, next)).toEqual([{ op: 'set_root_field', field, value }]);
    }
  });

  it('distinguishes hand-authored files with the same stem during a delayed save', () => {
    const doc = makeDoc();
    const items = ['a', 'b'].map((folder) => ({
      ...doc.lorebook[0],
      id: 'entry',
      file_path: `lorebook/${folder}/entry.md`,
    }));
    const saved = { ...doc, lorebook: items };
    const edited = { ...items[0], content: 'typing while saving' };
    const current = { ...doc, lorebook: [edited, items[1]] };
    expect(computeDirtyPaths(saved, current)).toEqual(['lorebook/a/entry.md']);
    const paths = items.map(({ id, file_path }) => ({ kind: 'lorebook', id, file_path }));
    expect(applyResolvedPaths(current, paths)).toBe(current);
    const reordered = { ...doc, lorebook: [items[1], edited] };
    paths[0].file_path = 'lorebook/moved/entry.md';
    const result = applyResolvedPaths(reordered, paths, saved);
    expect(result.lorebook).toEqual([items[1], { ...edited, file_path: paths[0].file_path }]);
  });

  it('computes exact dirty workspace paths for root fields, risup files, and keyed arrays', () => {
    const base = makeDoc();
    expect(computeDirtyPaths(base, base)).toEqual([]);

    const editedBody: WorkspaceDocument = {
      ...base,
      first_message: 'edited hello',
      lorebook: base.lorebook.map((item, idx) =>
        idx === 0 ? { ...item, content: 'edited A' } : item,
      ),
    };
    expect(computeDirtyPaths(base, editedBody)).toEqual(['first-message.md', 'lorebook/A.md']);

    const reordered: WorkspaceDocument = {
      ...base,
      lorebook: [base.lorebook[1], base.lorebook[0]],
    };
    expect(computeDirtyPaths(base, reordered)).toEqual(['lorebook/_order.yaml']);

    const risupBase: WorkspaceDocument = { ...base, kind: 'risup' };
    const risupEdited: WorkspaceDocument = {
      ...risupBase,
      description: 'new main prompt',
      first_message: 'new jailbreak',
    };
    expect(computeDirtyPaths(risupBase, risupEdited)).toEqual(['jailbreak.md', 'main-prompt.md']);
  });

  it('tracks set_onboarding patches and 3-file onboarding dirty paths', () => {
    const base = makeDoc();
    const ob = {
      enabled: true,
      mode: 'form',
      title: 'Intro',
      description: '',
      questions: [],
      html: '<div>hi</div>',
      full_custom_html: false,
      floating_button: false,
      floating_button_html: '',
    };
    const withOb: WorkspaceDocument = {
      ...base,
      onboarding: ob,
    };
    expect(computeWorkspacePatches(base, withOb)).toEqual([
      { op: 'set_onboarding', onboarding: ob },
    ]);
    expect(computeDirtyPaths(base, withOb)).toEqual([
      'onboarding/config.yaml',
      'onboarding/index.html',
    ]);

    const htmlOnly: WorkspaceDocument = {
      ...withOb,
      onboarding: {
        ...ob,
        html: '<div>edited</div>',
      },
    };
    expect(computeDirtyPaths(withOb, htmlOnly)).toEqual(['onboarding/index.html']);

    const fabOnly: WorkspaceDocument = {
      ...withOb,
      onboarding: {
        ...ob,
        floating_button_html: '<button>Open</button>',
      },
    };
    expect(computeDirtyPaths(withOb, fabOnly)).toEqual(['onboarding/floating-button.html']);

    const removed: WorkspaceDocument = {
      ...withOb,
      onboarding: undefined,
    };
    expect(computeWorkspacePatches(withOb, removed)).toEqual([
      { op: 'set_onboarding', onboarding: null },
    ]);
    expect(computeDirtyPaths(withOb, removed)).toEqual([
      'onboarding/config.yaml',
      'onboarding/index.html',
    ]);
  });
});
