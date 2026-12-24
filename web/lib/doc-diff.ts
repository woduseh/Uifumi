import type {
  ArtifactKind,
  CharacterOnboarding,
  ResolvedFilePath,
  RootTextField,
  WorkspaceDocument,
  WorkspacePatch,
} from './types';

export function onboardingConfigPart(ob: CharacterOnboarding) {
  return {
    enabled: ob.enabled,
    mode: ob.mode,
    title: ob.title,
    description: ob.description,
    full_custom_html: ob.full_custom_html,
    floating_button: ob.floating_button,
    questions: ob.questions,
    extra: ob.extra,
  };
}

export function deepEq(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (typeof a !== typeof b || a === null || b === null || typeof a !== 'object') {
    return false;
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i += 1) {
      if (!deepEq(a[i], b[i])) return false;
    }
    return true;
  }
  const objA = a as Record<string, unknown>;
  const objB = b as Record<string, unknown>;
  const keysA = Object.keys(objA).filter((k) => objA[k] !== undefined);
  const keysB = Object.keys(objB).filter((k) => objB[k] !== undefined);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (!Object.prototype.hasOwnProperty.call(objB, key)) return false;
    if (!deepEq(objA[key], objB[key])) return false;
  }
  return true;
}

export function rootFieldPath(kind: ArtifactKind, field: RootTextField): string {
  switch (field) {
    case 'description':
      return kind === 'risup' ? 'main-prompt.md' : 'description.md';
    case 'first_message':
      return kind === 'risup' ? 'jailbreak.md' : 'first-message.md';
    case 'scenario':
      return 'scenario.md';
    case 'personality':
      return 'personality.md';
    case 'global_note':
      return 'global-note.md';
    case 'creator_notes':
      return 'creator-notes.md';
    case 'example_message':
      return 'example-message.md';
    case 'variables':
      return 'variables.txt';
    case 'toggles':
      return 'toggles.txt';
    case 'background_html':
      return 'styles/background.html';
  }
}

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
  scenario: 'scenario',
  personality: 'personality',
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
      { op: 'set_onboarding', onboarding: next.onboarding ?? null },
      { op: 'set_greetings', greetings: next.greetings },
      { op: 'set_lorebook', lorebook: next.lorebook },
      { op: 'set_lua_triggers', lua_triggers: next.lua_triggers },
      { op: 'set_regex_scripts', regex_scripts: next.regex_scripts },
      { op: 'set_trigger_scripts', trigger_scripts: next.trigger_scripts },
      { op: 'set_prompts', prompts: next.prompts },
    );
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

  if ((prev.onboarding ?? null) !== (next.onboarding ?? null)) {
    patches.push({ op: 'set_onboarding', onboarding: next.onboarding ?? null });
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

function collectDirtyArrayPaths<T extends { id?: string; file_path: string }>(
  baseArr: T[],
  currArr: T[],
  orderPath: string,
  getKey: (item: T, idx: number) => string,
  orderMetaChanged: (baseItem: T, currItem: T) => boolean,
  out: Set<string>,
) {
  if (deepEq(baseArr, currArr)) return;

  const baseKeys = baseArr.map((item, idx) => getKey(item, idx));
  const currKeys = currArr.map((item, idx) => getKey(item, idx));
  if (baseKeys.length !== currKeys.length || baseKeys.some((k, idx) => k !== currKeys[idx])) {
    out.add(orderPath);
  }

  const baseMap = new Map<string, T>();
  baseArr.forEach((item, idx) => baseMap.set(getKey(item, idx), item));
  const currMap = new Map<string, T>();
  currArr.forEach((item, idx) => currMap.set(getKey(item, idx), item));

  for (const [key, currItem] of currMap) {
    const baseItem = baseMap.get(key);
    if (!baseItem) {
      out.add(orderPath);
      if (currItem.file_path) out.add(currItem.file_path);
      continue;
    }
    if (!deepEq(baseItem, currItem)) {
      if (currItem.file_path) out.add(currItem.file_path);
      if (baseItem.file_path && baseItem.file_path !== currItem.file_path) {
        out.add(baseItem.file_path);
        out.add(orderPath);
      }
      if (orderMetaChanged(baseItem, currItem)) {
        out.add(orderPath);
      }
    }
  }

  for (const [key, baseItem] of baseMap) {
    if (!currMap.has(key)) {
      out.add(orderPath);
      if (baseItem.file_path) out.add(baseItem.file_path);
    }
  }
}

export function computeDirtyPaths(
  base: WorkspaceDocument | null,
  curr: WorkspaceDocument,
): string[] {
  if (!base || base.workspace_dir !== curr.workspace_dir) return [];
  const out = new Set<string>();

  if (!deepEq(base.manifest, curr.manifest)) {
    out.add('uifumi.yaml');
  }
  for (const { key, field } of ROOT_FIELDS) {
    if (base[key] !== curr[key]) {
      out.add(rootFieldPath(curr.kind, field));
    }
  }
  if (!deepEq(base.trigger_scripts, curr.trigger_scripts)) {
    out.add('scripts/triggers.json');
  }

  const baseOb = base.onboarding ?? null;
  const currOb = curr.onboarding ?? null;
  if (baseOb || currOb) {
    if (!baseOb || !currOb || !deepEq(onboardingConfigPart(baseOb), onboardingConfigPart(currOb))) {
      out.add('onboarding/config.yaml');
    }
    if ((baseOb?.html ?? '') !== (currOb?.html ?? '')) {
      out.add('onboarding/index.html');
    }
    if ((baseOb?.floating_button_html ?? '') !== (currOb?.floating_button_html ?? '')) {
      out.add('onboarding/floating-button.html');
    }
  }

  collectDirtyArrayPaths(
    base.greetings,
    curr.greetings,
    'greetings/_order.yaml',
    (g, i) => g.id || g.file_path || `greeting_${i}`,
    (b, c) => b.title !== c.title,
    out,
  );
  collectDirtyArrayPaths(
    base.lorebook,
    curr.lorebook,
    'lorebook/_order.yaml',
    (l, i) => l.id || l.file_path || `lore_${i}`,
    (b, c) =>
      b.mode === 'folder' ||
      c.mode === 'folder' ||
      b.folder_id !== c.folder_id ||
      b.comment !== c.comment,
    out,
  );
  collectDirtyArrayPaths(
    base.lua_triggers,
    curr.lua_triggers,
    'scripts/lua/_order.yaml',
    (s, i) => s.id || s.file_path || s.name || `lua_${i}`,
    (b, c) =>
      b.name !== c.name ||
      b.event !== c.event ||
      b.trigger_id !== c.trigger_id ||
      b.low_level_access !== c.low_level_access,
    out,
  );
  collectDirtyArrayPaths(
    base.regex_scripts,
    curr.regex_scripts,
    'scripts/regex/_order.yaml',
    (r, i) => r.id || r.file_path || r.comment || `regex_${i}`,
    () => false,
    out,
  );
  collectDirtyArrayPaths(
    base.prompts,
    curr.prompts,
    'prompts/_order.yaml',
    (p, i) => p.id || p.file_path || `prompt_${i}`,
    () => false,
    out,
  );

  return [...out].sort();
}
