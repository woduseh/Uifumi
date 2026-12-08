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

  it('emits set_illustration_profiles patch when illustration_profiles changes', () => {
    const prev = makeDoc();
    const profiles = [{ id: 'p1', name: 'Bot' }];
    const added: WorkspaceDocument = { ...prev, illustration_profiles: profiles };
    expect(computeWorkspacePatches(prev, added)).toEqual([
      { op: 'set_illustration_profiles', illustration_profiles: profiles },
    ]);

    const cleared: WorkspaceDocument = { ...added, illustration_profiles: undefined };
    expect(computeWorkspacePatches(added, cleared)).toEqual([
      { op: 'set_illustration_profiles', illustration_profiles: undefined },
    ]);
  });

  it('emits set_translation_guide patch when translation_guide changes', () => {
    const prev = makeDoc();
    const guide = { instructions: '존댓말 유지', terms: [{ source: 'Vela', target: '벨라' }] };
    const added: WorkspaceDocument = { ...prev, translation_guide: guide };
    expect(computeWorkspacePatches(prev, added)).toEqual([
      { op: 'set_translation_guide', translation_guide: guide },
    ]);

    const cleared: WorkspaceDocument = { ...added, translation_guide: undefined };
    expect(computeWorkspacePatches(added, cleared)).toEqual([
      { op: 'set_translation_guide', translation_guide: undefined },
    ]);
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
});
