import {
  ROOT_FIELD_KEYS,
  type RootTextFieldKey,
  type WorkspaceItem,
  computeDirtyPaths,
  deepEq,
  hasSeparateContent,
  itemOrderPart,
  onboardingConfigPart,
  rootFieldPath,
  workspaceItemKey,
} from './doc-diff';
import type { CharacterOnboarding, RootTextField, WorkspaceDocument } from './types';

const ROOT_FIELD_LABELS: Record<RootTextField, string> = {
  description: '설명',
  first_message: '첫 메시지',
  scenario: '시나리오',
  personality: '성격',
  global_note: '글로벌 노트',
  creator_notes: '제작자 노트',
  example_message: '예시 대화',
  variables: '기본 변수',
  toggles: '토글',
  background_html: '배경 스타일',
};

export interface MergeResult {
  merged: WorkspaceDocument;
  baseline: WorkspaceDocument;
  updatedLabels: string[];
  conflicts: string[];
  conflictPaths: string[];
}

function indexItems<T extends { file_path: string; id: string }>(items: T[]) {
  return new Map(items.map((item) => [workspaceItemKey(item), item]));
}

function mergeSource(base: unknown, local: unknown, disk: unknown) {
  if (deepEq(local, base) || deepEq(local, disk)) return 'disk';
  return deepEq(disk, base) ? 'local' : 'conflict';
}

function mergeKeyedArray<T extends WorkspaceItem>(
  baseArr: T[],
  currArr: T[],
  diskArr: T[],
  sectionLabel: string,
  updatedLabels: string[],
  conflicts: string[],
): T[] {
  if (deepEq(baseArr, currArr)) {
    if (!deepEq(baseArr, diskArr)) updatedLabels.push(sectionLabel);
    return diskArr;
  }
  if (deepEq(baseArr, diskArr)) {
    return currArr;
  }

  const base = indexItems(baseArr);
  const local = indexItems(currArr);
  const disk = indexItems(diskArr);
  const baseKeys = [...base.keys()];
  const localKeys = [...local.keys()];
  const diskKeys = [...disk.keys()];
  const localOrderChanged = !deepEq(baseKeys, localKeys);
  if (localOrderChanged && !deepEq(baseKeys, diskKeys) && !deepEq(localKeys, diskKeys)) {
    conflicts.push(`${sectionLabel} 순서`);
  }

  // A local text edit alone must not undo an external _order.yaml change.
  // Keep a locally edited entry in place if it disappeared on disk.
  const keys = localOrderChanged ? [...new Set([...localKeys, ...diskKeys])] : diskKeys;
  if (!localOrderChanged) {
    localKeys.forEach((key, index) => {
      if (!disk.has(key) && !deepEq(local.get(key), base.get(key))) keys.splice(index, 0, key);
    });
  }
  const out: T[] = [];
  for (const key of keys) {
    const before = base.get(key);
    const ours = local.get(key);
    const theirs = disk.get(key);
    if (
      before &&
      ours &&
      theirs &&
      hasSeparateContent(before) &&
      hasSeparateContent(ours) &&
      hasSeparateContent(theirs)
    ) {
      const metadata = mergeSource(
        itemOrderPart(before),
        itemOrderPart(ours),
        itemOrderPart(theirs),
      );
      const text = mergeSource(before.content, ours.content, theirs.content);
      if (metadata === 'conflict' || text === 'conflict') {
        conflicts.push(`${sectionLabel} (${key})`);
      }
      out.push({
        ...(metadata === 'disk' ? theirs : ours),
        content: text === 'disk' ? theirs.content : ours.content,
      });
    } else {
      const source = mergeSource(before, ours, theirs);
      if (source === 'conflict') conflicts.push(`${sectionLabel} (${key})`);
      const item = source === 'disk' ? theirs : ours;
      if (item) out.push(item);
    }
  }

  if (!deepEq(currArr, out)) updatedLabels.push(sectionLabel);
  return out;
}

export function mergeExternalWorkspace(
  base: WorkspaceDocument | null,
  current: WorkspaceDocument,
  reported: WorkspaceDocument,
  buffered?: WorkspaceDocument | null,
): MergeResult {
  if (!base) {
    return {
      merged: reported,
      baseline: reported,
      updatedLabels: ['전체'],
      conflicts: [],
      conflictPaths: [],
    };
  }

  // A partial reload echoes buffered local drafts for files it didn't read.
  // Only the differences from the previous reply came from disk.
  const disk = buffered
    ? {
        ...mergeAcceptedDiskPaths(base, reported, computeDirtyPaths(buffered, reported)),
        assets: reported.assets,
      }
    : reported;

  const updatedLabels: string[] = [];
  const conflicts: string[] = [];

  const mergeScalar = <K extends keyof WorkspaceDocument>(
    field: K,
    label: string,
  ): WorkspaceDocument[K] => {
    const b = base[field];
    const c = current[field];
    const d = disk[field];
    const source = mergeSource(b, c, d);
    if (source === 'disk') {
      if (!deepEq(d, c)) updatedLabels.push(label);
      return d;
    }
    if (source === 'conflict') conflicts.push(label);
    return c;
  };

  if (!deepEq(current.assets, disk.assets)) {
    updatedLabels.push('에셋');
  }

  const mergedRootFields = {} as Record<RootTextFieldKey, string>;
  for (const [field, key] of Object.entries(ROOT_FIELD_KEYS) as Array<
    [RootTextField, RootTextFieldKey]
  >) {
    mergedRootFields[key] = mergeScalar(key, ROOT_FIELD_LABELS[field]);
  }

  const mergeOnboarding = (): CharacterOnboarding | null | undefined => {
    const b = base.onboarding ?? null;
    const c = current.onboarding ?? null;
    const d = disk.onboarding ?? null;
    if (deepEq(c, b)) {
      if (!deepEq(d, b)) updatedLabels.push('온보딩');
      return disk.onboarding;
    }
    if (deepEq(d, b)) {
      return current.onboarding;
    }
    if (b && c && d) {
      let configSrc = c;
      const bCfg = onboardingConfigPart(b);
      const cCfg = onboardingConfigPart(c);
      const dCfg = onboardingConfigPart(d);
      if (deepEq(cCfg, bCfg)) {
        if (!deepEq(dCfg, bCfg)) {
          configSrc = d;
          updatedLabels.push('온보딩 설정');
        }
      } else if (!deepEq(dCfg, bCfg) && !deepEq(cCfg, dCfg)) {
        conflicts.push('온보딩 설정');
      }

      let mergedHtml = c.html;
      if (c.html === b.html) {
        if (d.html !== b.html) {
          mergedHtml = d.html;
          updatedLabels.push('온보딩 HTML');
        }
      } else if (d.html !== b.html && c.html !== d.html) {
        conflicts.push('온보딩 HTML');
      }

      let mergedFab = c.floating_button_html;
      if (c.floating_button_html === b.floating_button_html) {
        if (d.floating_button_html !== b.floating_button_html) {
          mergedFab = d.floating_button_html;
          updatedLabels.push('온보딩 플로팅 버튼');
        }
      } else if (
        d.floating_button_html !== b.floating_button_html &&
        c.floating_button_html !== d.floating_button_html
      ) {
        conflicts.push('온보딩 플로팅 버튼');
      }

      return {
        ...configSrc,
        html: mergedHtml,
        floating_button_html: mergedFab,
      };
    }

    if (!deepEq(c, d)) {
      conflicts.push('온보딩');
    }
    return current.onboarding;
  };

  const merged: WorkspaceDocument = {
    workspace_dir: disk.workspace_dir,
    kind: disk.kind,
    manifest: mergeScalar('manifest', 'uifumi.yaml'),
    ...mergedRootFields,
    onboarding: mergeOnboarding(),
    greetings: mergeKeyedArray(
      base.greetings,
      current.greetings,
      disk.greetings,
      '인사말',
      updatedLabels,
      conflicts,
    ),
    lorebook: mergeKeyedArray(
      base.lorebook,
      current.lorebook,
      disk.lorebook,
      '로어북',
      updatedLabels,
      conflicts,
    ),
    lua_triggers: mergeKeyedArray(
      base.lua_triggers,
      current.lua_triggers,
      disk.lua_triggers,
      'Lua',
      updatedLabels,
      conflicts,
    ),
    regex_scripts: mergeKeyedArray(
      base.regex_scripts,
      current.regex_scripts,
      disk.regex_scripts,
      '정규식',
      updatedLabels,
      conflicts,
    ),
    trigger_scripts: mergeScalar('trigger_scripts', '트리거'),
    prompts: mergeKeyedArray(
      base.prompts,
      current.prompts,
      disk.prompts,
      '프롬프트',
      updatedLabels,
      conflicts,
    ),
    assets: disk.assets,
  };

  if (!conflicts.length) {
    return { merged, baseline: disk, updatedLabels, conflicts, conflictPaths: [] };
  }

  // skipBaselinePaths was captured before the reload. Also guard paths
  // edited during the read, even if the backend advanced their baseline.
  const dirty = new Set(computeDirtyPaths(base, current));
  const incoming = computeDirtyPaths(base, disk);
  const pending = new Set(computeDirtyPaths(disk, merged));
  const conflictPaths = incoming.filter((path) => dirty.has(path) && pending.has(path));
  const baseline = mergeAcceptedDiskPaths(
    base,
    disk,
    incoming.filter((p) => !dirty.has(p)),
  );
  return { merged, baseline, updatedLabels, conflicts, conflictPaths };
}

function normRelPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/^\/+/, '');
}

function mergeAcceptedArray<T extends WorkspaceItem>(
  currentArr: T[],
  diskArr: T[],
  orderPath: string,
  accepted: Set<string>,
): T[] {
  const prefix = orderPath.slice(0, orderPath.lastIndexOf('/') + 1);
  if (![...accepted].some((path) => path.startsWith(prefix))) return currentArr;

  const orderAccepted = accepted.has(orderPath);
  const local = indexItems(currentArr);
  const disk = indexItems(diskArr);
  const keys = orderAccepted
    ? [...disk.keys(), ...local.keys()]
    : [...local.keys(), ...disk.keys()];
  const out: T[] = [];
  for (const key of new Set(keys)) {
    const ours = local.get(key);
    const theirs = disk.get(key);
    const takeBody = accepted.has(normRelPath(key));
    const metadata = orderAccepted ? theirs : ours;
    if (ours && theirs && hasSeparateContent(ours) && hasSeparateContent(theirs)) {
      out.push({
        ...(orderAccepted ? theirs : ours),
        content: takeBody ? theirs.content : ours.content,
      });
      continue;
    }
    const existing = ours ?? theirs;
    const item =
      existing && 'mode' in existing && existing.mode === 'folder'
        ? metadata
        : takeBody
          ? theirs
          : (ours ?? metadata);
    if (item) out.push(item);
  }
  return out;
}

export function mergeAcceptedDiskPaths(
  current: WorkspaceDocument,
  disk: WorkspaceDocument,
  acceptedPaths: string[],
): WorkspaceDocument {
  if (acceptedPaths.length === 0) return current;
  const accepted = new Set(acceptedPaths.map(normRelPath));

  const next: WorkspaceDocument = {
    ...current,
    assets: disk.assets,
  };

  if (accepted.has('uifumi.yaml')) {
    next.manifest = disk.manifest;
  }
  for (const [field, key] of Object.entries(ROOT_FIELD_KEYS) as Array<
    [RootTextField, RootTextFieldKey]
  >) {
    if (accepted.has(rootFieldPath(current.kind, field))) {
      next[key] = disk[key];
    }
  }
  if (accepted.has('scripts/triggers.json')) {
    next.trigger_scripts = disk.trigger_scripts;
  }

  const acceptObConfig = accepted.has('onboarding/config.yaml');
  const acceptObHtml = accepted.has('onboarding/index.html');
  const acceptObFab = accepted.has('onboarding/floating-button.html');
  if (acceptObConfig || acceptObHtml || acceptObFab) {
    const diskOb = disk.onboarding ?? null;
    const currOb = current.onboarding ?? null;
    if (!diskOb) {
      if (acceptObConfig) {
        next.onboarding = undefined;
      } else if (currOb) {
        next.onboarding = {
          ...currOb,
          html: acceptObHtml ? '' : currOb.html,
          floating_button_html: acceptObFab ? '' : currOb.floating_button_html,
        };
      }
    } else {
      const baseOb: CharacterOnboarding = currOb
        ? { ...currOb }
        : {
            ...diskOb,
            html: '',
            floating_button_html: '',
          };
      if (acceptObConfig) {
        baseOb.enabled = diskOb.enabled;
        baseOb.mode = diskOb.mode;
        baseOb.title = diskOb.title;
        baseOb.description = diskOb.description;
        baseOb.full_custom_html = diskOb.full_custom_html;
        baseOb.floating_button = diskOb.floating_button;
        baseOb.questions = diskOb.questions;
        baseOb.extra = diskOb.extra;
      }
      if (acceptObHtml) {
        baseOb.html = diskOb.html;
      }
      if (acceptObFab) {
        baseOb.floating_button_html = diskOb.floating_button_html;
      }
      next.onboarding = baseOb;
    }
  }

  next.greetings = mergeAcceptedArray(
    current.greetings,
    disk.greetings,
    'greetings/_order.yaml',
    accepted,
  );
  next.lorebook = mergeAcceptedArray(
    current.lorebook,
    disk.lorebook,
    'lorebook/_order.yaml',
    accepted,
  );
  next.lua_triggers = mergeAcceptedArray(
    current.lua_triggers,
    disk.lua_triggers,
    'scripts/lua/_order.yaml',
    accepted,
  );
  next.regex_scripts = mergeAcceptedArray(
    current.regex_scripts,
    disk.regex_scripts,
    'scripts/regex/_order.yaml',
    accepted,
  );
  next.prompts = mergeAcceptedArray(current.prompts, disk.prompts, 'prompts/_order.yaml', accepted);

  return next;
}
