import type { ResolvedFilePath, RootTextField, WorkspaceDocument, WorkspacePatch } from './types';

function findSingleChangedIndex<T>(prev: T[], next: T[]): number | null {
  if (prev === next || prev.length !== next.length) return null;
  let changedIdx = -1;
  for (let i = 0; i < prev.length; i += 1) {
    if (prev[i] !== next[i]) {
      if (changedIdx !== -1) return null;
      changedIdx = i;
    }
  }
  return changedIdx >= 0 ? changedIdx : null;
}

type StringDocKey = {
  [K in keyof WorkspaceDocument]: WorkspaceDocument[K] extends string ? K : never;
}[keyof WorkspaceDocument];

export const ROOT_FIELD_KEYS = {
  description: 'description',
  first_message: 'first_message',
  global_note: 'global_note',
  creator_notes: 'creator_notes',
  example_message: 'example_message',
  variables: 'variables',
  toggles: 'toggles',
  background_html: 'background_html',
} as const satisfies Record<RootTextField, StringDocKey>;

export type RootTextFieldKey = (typeof ROOT_FIELD_KEYS)[RootTextField];

const ROOT_FIELDS = (
  Object.entries(ROOT_FIELD_KEYS) as Array<[RootTextField, RootTextFieldKey]>
).map(([field, key]) => ({ key, field }));

export function computeWorkspacePatches(
  prev: WorkspaceDocument | null,
  next: WorkspaceDocument,
): WorkspacePatch[] {
  if (!prev || prev.workspace_dir !== next.workspace_dir) {
    const full: WorkspacePatch[] = [{ op: 'set_manifest', manifest: next.manifest }];
    for (const { key, field } of ROOT_FIELDS) {
      full.push({ op: 'set_root_field', field, value: next[key] });
    }
    full.push(
      { op: 'set_greetings', greetings: next.greetings },
      { op: 'set_lorebook', lorebook: next.lorebook },
      { op: 'set_lua_triggers', lua_triggers: next.lua_triggers },
      { op: 'set_regex_scripts', regex_scripts: next.regex_scripts },
      { op: 'set_trigger_scripts', trigger_scripts: next.trigger_scripts },
      { op: 'set_prompts', prompts: next.prompts },
    );
    if (next.illustration_profiles !== undefined) {
      full.push({
        op: 'set_illustration_profiles',
        illustration_profiles: next.illustration_profiles,
      });
    }
    if (next.translation_guide !== undefined) {
      full.push({
        op: 'set_translation_guide',
        translation_guide: next.translation_guide,
      });
    }
    return full;
  }

  const patches: WorkspacePatch[] = [];

  if (prev.manifest !== next.manifest) {
    patches.push({ op: 'set_manifest', manifest: next.manifest });
  }

  for (const { key, field } of ROOT_FIELDS) {
    if (prev[key] !== next[key]) {
      patches.push({ op: 'set_root_field', field, value: next[key] });
    }
  }

  if (prev.greetings !== next.greetings) {
    const idx = findSingleChangedIndex(prev.greetings, next.greetings);
    if (idx !== null) {
      patches.push({ op: 'upsert_greeting', index: idx, item: next.greetings[idx] });
    } else {
      patches.push({ op: 'set_greetings', greetings: next.greetings });
    }
  }

  if (prev.lorebook !== next.lorebook) {
    const idx = findSingleChangedIndex(prev.lorebook, next.lorebook);
    if (idx !== null) {
      patches.push({ op: 'upsert_lorebook_item', index: idx, item: next.lorebook[idx] });
    } else {
      patches.push({ op: 'set_lorebook', lorebook: next.lorebook });
    }
  }

  if (prev.lua_triggers !== next.lua_triggers) {
    const idx = findSingleChangedIndex(prev.lua_triggers, next.lua_triggers);
    if (idx !== null) {
      patches.push({ op: 'upsert_lua_trigger', index: idx, item: next.lua_triggers[idx] });
    } else {
      patches.push({ op: 'set_lua_triggers', lua_triggers: next.lua_triggers });
    }
  }

  if (prev.regex_scripts !== next.regex_scripts) {
    const idx = findSingleChangedIndex(prev.regex_scripts, next.regex_scripts);
    if (idx !== null) {
      patches.push({ op: 'upsert_regex_script', index: idx, item: next.regex_scripts[idx] });
    } else {
      patches.push({ op: 'set_regex_scripts', regex_scripts: next.regex_scripts });
    }
  }

  if (prev.trigger_scripts !== next.trigger_scripts) {
    patches.push({ op: 'set_trigger_scripts', trigger_scripts: next.trigger_scripts });
  }

  if (prev.prompts !== next.prompts) {
    const idx = findSingleChangedIndex(prev.prompts, next.prompts);
    if (idx !== null) {
      patches.push({ op: 'upsert_prompt_block', index: idx, item: next.prompts[idx] });
    } else {
      patches.push({ op: 'set_prompts', prompts: next.prompts });
    }
  }

  if (prev.illustration_profiles !== next.illustration_profiles) {
    patches.push({
      op: 'set_illustration_profiles',
      illustration_profiles: next.illustration_profiles,
    });
  }

  if (prev.translation_guide !== next.translation_guide) {
    patches.push({
      op: 'set_translation_guide',
      translation_guide: next.translation_guide,
    });
  }

  return patches;
}

export function applyResolvedPaths(
  curr: WorkspaceDocument,
  resolved: ResolvedFilePath[],
): WorkspaceDocument {
  if (!resolved.length) return curr;
  const mapByKind = new Map<string, Map<string, string>>();
  for (const item of resolved) {
    let bucket = mapByKind.get(item.kind);
    if (!bucket) {
      bucket = new Map<string, string>();
      mapByKind.set(item.kind, bucket);
    }
    bucket.set(item.id, item.file_path);
  }

  const patchArr = <T extends { id?: string; file_path: string }>(arr: T[], kind: string): T[] => {
    const bucket = mapByKind.get(kind);
    if (!bucket || bucket.size === 0) return arr;
    let changed = false;
    const next = arr.map((entry) => {
      const nextPath = entry.id ? bucket.get(entry.id) : undefined;
      if (nextPath && entry.file_path !== nextPath) {
        changed = true;
        return { ...entry, file_path: nextPath };
      }
      return entry;
    });
    return changed ? next : arr;
  };

  const greetings = patchArr(curr.greetings, 'greeting');
  const lorebook = patchArr(curr.lorebook, 'lorebook');
  const lua_triggers = patchArr(curr.lua_triggers, 'lua');
  const regex_scripts = patchArr(curr.regex_scripts, 'regex');
  const prompts = patchArr(curr.prompts, 'prompt');

  if (
    greetings === curr.greetings &&
    lorebook === curr.lorebook &&
    lua_triggers === curr.lua_triggers &&
    regex_scripts === curr.regex_scripts &&
    prompts === curr.prompts
  ) {
    return curr;
  }

  return { ...curr, greetings, lorebook, lua_triggers, regex_scripts, prompts };
}
