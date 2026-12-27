import type {
  ArtifactKind,
  CharacterOnboarding,
  GreetingItem,
  LuaTriggerItem,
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

// Legacy files can derive their ID from a non-unique stem or their list position.
// New items only have an ID until the first save assigns their path.
export function workspaceItemKey(item: { file_path: string; id: string }): string {
  return item.file_path || item.id;
}

export type WorkspaceItem = WorkspaceDocument[
  | 'greetings'
  | 'lorebook'
  | 'lua_triggers'
  | 'regex_scripts'
  | 'prompts'][number];

// Greetings and Lua keep only content in the text file. Their other fields and
// lore folder records belong to the section's _order.yaml.
export function hasSeparateContent(item: WorkspaceItem): item is GreetingItem | LuaTriggerItem {
  return 'title' in item || 'event' in item;
}

export function itemOrderPart(item: WorkspaceItem) {
  if (hasSeparateContent(item)) return { ...item, content: undefined };
  if ('mode' in item) return item.mode === 'folder' ? item : item.folder_id;
  return undefined;
}

function itemBody(item: WorkspaceItem) {
  if (hasSeparateContent(item)) return item.content;
  if ('mode' in item && item.mode === 'folder') return undefined;
  return item;
}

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

  if (!deepEq(prev.manifest, next.manifest)) {
    patches.push({ op: 'set_manifest', manifest: next.manifest });
  }

  for (const { key, field } of ROOT_FIELDS) {
    if (prev[key] !== next[key]) {
      patches.push({ op: 'set_root_field', field, value: next[key] });
    }
  }

  if (!deepEq(prev.onboarding ?? null, next.onboarding ?? null)) {
    patches.push({ op: 'set_onboarding', onboarding: next.onboarding ?? null });
  }

  // Reloaded documents have fresh object identities even for untouched files.
  // Keep the same single-item patch shape after reload as during normal typing.
  function appendList<T>(
    before: T[],
    after: T[],
    replace: WorkspacePatch,
    upsert: (index: number, item: T) => WorkspacePatch,
  ) {
    if (before === after) return;
    if (before.length !== after.length) {
      patches.push(replace);
      return;
    }
    let changed = -1;
    for (let i = 0; i < before.length; i++) {
      if (deepEq(before[i], after[i])) continue;
      if (changed !== -1) {
        patches.push(replace);
        return;
      }
      changed = i;
    }
    if (changed !== -1) patches.push(upsert(changed, after[changed]));
  }

  appendList(
    prev.greetings,
    next.greetings,
    { op: 'set_greetings', greetings: next.greetings },
    (index, item) => ({ op: 'upsert_greeting', index, item }),
  );
  appendList(
    prev.lorebook,
    next.lorebook,
    { op: 'set_lorebook', lorebook: next.lorebook },
    (index, item) => ({ op: 'upsert_lorebook_item', index, item }),
  );
  appendList(
    prev.lua_triggers,
    next.lua_triggers,
    { op: 'set_lua_triggers', lua_triggers: next.lua_triggers },
    (index, item) => ({ op: 'upsert_lua_trigger', index, item }),
  );
  appendList(
    prev.regex_scripts,
    next.regex_scripts,
    { op: 'set_regex_scripts', regex_scripts: next.regex_scripts },
    (index, item) => ({ op: 'upsert_regex_script', index, item }),
  );
  if (!deepEq(prev.trigger_scripts, next.trigger_scripts)) {
    patches.push({ op: 'set_trigger_scripts', trigger_scripts: next.trigger_scripts });
  }
  appendList(
    prev.prompts,
    next.prompts,
    { op: 'set_prompts', prompts: next.prompts },
    (index, item) => ({ op: 'upsert_prompt_block', index, item }),
  );

  return patches;
}

export function applyResolvedPaths(
  curr: WorkspaceDocument,
  resolved: ResolvedFilePath[],
  saved: WorkspaceDocument = curr,
): WorkspaceDocument {
  if (!resolved.length) return curr;
  const mapByKind = new Map<string, Map<string, string[]>>();
  for (const item of resolved) {
    let bucket = mapByKind.get(item.kind);
    if (!bucket) {
      bucket = new Map<string, string[]>();
      mapByKind.set(item.kind, bucket);
    }
    const paths = bucket.get(item.id);
    if (paths) paths.push(item.file_path);
    else bucket.set(item.id, [item.file_path]);
  }

  const patchArr = <T extends { id: string; file_path: string }>(
    arr: T[],
    snapshot: T[],
    kind: string,
  ): T[] => {
    const bucket = mapByKind.get(kind);
    if (!bucket || bucket.size === 0) return arr;
    // Rust returns paths in save order, which can differ from the latest local order.
    const updates = new Map<string, string>();
    for (const entry of snapshot) {
      const path = bucket.get(entry.id)?.shift();
      if (path && path !== entry.file_path) updates.set(workspaceItemKey(entry), path);
    }
    if (!updates.size) return arr;
    return arr.map((entry) => {
      const path = updates.get(workspaceItemKey(entry));
      return path ? { ...entry, file_path: path } : entry;
    });
  };

  const greetings = patchArr(curr.greetings, saved.greetings, 'greeting');
  const lorebook = patchArr(curr.lorebook, saved.lorebook, 'lorebook');
  const lua_triggers = patchArr(curr.lua_triggers, saved.lua_triggers, 'lua');
  const regex_scripts = patchArr(curr.regex_scripts, saved.regex_scripts, 'regex');
  const prompts = patchArr(curr.prompts, saved.prompts, 'prompt');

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

function collectDirtyArrayPaths<T extends WorkspaceItem>(
  baseArr: T[],
  currArr: T[],
  orderPath: string,
  out: Set<string>,
) {
  if (deepEq(baseArr, currArr)) return;

  const baseKeys = baseArr.map(workspaceItemKey);
  const currKeys = currArr.map(workspaceItemKey);
  if (baseKeys.length !== currKeys.length || baseKeys.some((k, idx) => k !== currKeys[idx])) {
    out.add(orderPath);
  }

  const baseMap = new Map<string, T>();
  baseArr.forEach((item, idx) => baseMap.set(baseKeys[idx], item));
  const currMap = new Map<string, T>();
  currArr.forEach((item, idx) => currMap.set(currKeys[idx], item));

  for (const [key, currItem] of currMap) {
    const baseItem = baseMap.get(key);
    if (!baseItem) {
      out.add(orderPath);
      if (currItem.file_path && itemBody(currItem) !== undefined) out.add(currItem.file_path);
      continue;
    }
    if (baseItem === currItem) continue;
    if (currItem.file_path && !deepEq(itemBody(baseItem), itemBody(currItem))) {
      out.add(currItem.file_path);
    }
    if (!deepEq(itemOrderPart(baseItem), itemOrderPart(currItem))) {
      out.add(orderPath);
    }
  }

  for (const [key, baseItem] of baseMap) {
    if (!currMap.has(key)) {
      out.add(orderPath);
      if (baseItem.file_path && itemBody(baseItem) !== undefined) out.add(baseItem.file_path);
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

  collectDirtyArrayPaths(base.greetings, curr.greetings, 'greetings/_order.yaml', out);
  collectDirtyArrayPaths(base.lorebook, curr.lorebook, 'lorebook/_order.yaml', out);
  collectDirtyArrayPaths(base.lua_triggers, curr.lua_triggers, 'scripts/lua/_order.yaml', out);
  collectDirtyArrayPaths(base.regex_scripts, curr.regex_scripts, 'scripts/regex/_order.yaml', out);
  collectDirtyArrayPaths(base.prompts, curr.prompts, 'prompts/_order.yaml', out);

  return [...out].sort();
}
