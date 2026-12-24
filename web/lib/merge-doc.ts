import {
  ROOT_FIELD_KEYS,
  type RootTextFieldKey,
  deepEq,
  onboardingConfigPart,
  rootFieldPath,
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
  updatedLabels: string[];
  conflicts: string[];
}

function mergeKeyedArray<T>(
  baseArr: T[],
  currArr: T[],
  diskArr: T[],
  getKey: (item: T, idx: number) => string,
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

  const baseMap = new Map<string, T>();
  baseArr.forEach((item, idx) => baseMap.set(getKey(item, idx), item));
  const diskMap = new Map<string, T>();
  diskArr.forEach((item, idx) => diskMap.set(getKey(item, idx), item));

  const out: T[] = [];
  const emitted = new Set<string>();
  let anyUpdated = false;

  for (let i = 0; i < currArr.length; i++) {
    const currItem = currArr[i];
    const key = getKey(currItem, i);
    emitted.add(key);
    const baseItem = baseMap.get(key);
    const diskItem = diskMap.get(key);

    if (diskItem === undefined) {
      if (baseItem !== undefined && deepEq(currItem, baseItem)) {
        anyUpdated = true;
        continue;
      }
      out.push(currItem);
      continue;
    }

    if (baseItem !== undefined) {
      const currUnchanged = deepEq(currItem, baseItem);
      const diskUnchanged = deepEq(diskItem, baseItem);
      if (currUnchanged && !diskUnchanged) {
        out.push(diskItem);
        anyUpdated = true;
        continue;
      }
      if (!currUnchanged && !diskUnchanged && !deepEq(currItem, diskItem)) {
        conflicts.push(`${sectionLabel} (${key})`);
      }
    }
    out.push(currItem);
  }

  for (let i = 0; i < diskArr.length; i++) {
    const diskItem = diskArr[i];
    const key = getKey(diskItem, i);
    if (!emitted.has(key) && !baseMap.has(key)) {
      out.push(diskItem);
      anyUpdated = true;
    }
  }

  if (anyUpdated) updatedLabels.push(sectionLabel);
  return out;
}

export function mergeExternalWorkspace(
  base: WorkspaceDocument | null,
  current: WorkspaceDocument,
  disk: WorkspaceDocument,
): MergeResult {
  if (!base) {
    return { merged: disk, updatedLabels: ['전체'], conflicts: [] };
  }

  const updatedLabels: string[] = [];
  const conflicts: string[] = [];

  const mergeScalar = <K extends keyof WorkspaceDocument>(
    field: K,
    label: string,
  ): WorkspaceDocument[K] => {
    const b = base[field];
    const c = current[field];
    const d = disk[field];
    if (deepEq(c, b)) {
      if (!deepEq(d, b)) updatedLabels.push(label);
      return d;
    }
    if (!deepEq(d, b) && !deepEq(c, d)) {
      conflicts.push(label);
    }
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
      (g, i) => g.id || g.file_path || `greeting_${i}`,
      '인사말',
      updatedLabels,
      conflicts,
    ),
    lorebook: mergeKeyedArray(
      base.lorebook,
      current.lorebook,
      disk.lorebook,
      (l, i) => l.id || l.file_path || `lore_${i}`,
      '로어북',
      updatedLabels,
      conflicts,
    ),
    lua_triggers: mergeKeyedArray(
      base.lua_triggers,
      current.lua_triggers,
      disk.lua_triggers,
      (s, i) => s.id || s.file_path || s.name || `lua_${i}`,
      'Lua',
      updatedLabels,
      conflicts,
    ),
    regex_scripts: mergeKeyedArray(
      base.regex_scripts,
      current.regex_scripts,
      disk.regex_scripts,
      (r, i) => r.id || r.file_path || r.comment || `regex_${i}`,
      '정규식',
      updatedLabels,
      conflicts,
    ),
    trigger_scripts: mergeScalar('trigger_scripts', '트리거'),
    prompts: mergeKeyedArray(
      base.prompts,
      current.prompts,
      disk.prompts,
      (p, i) => p.id || p.file_path || `prompt_${i}`,
      '프롬프트',
      updatedLabels,
      conflicts,
    ),
    assets: disk.assets,
  };

  return { merged, updatedLabels, conflicts };
}

function normRelPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/^\/+/, '');
}

function mergeAcceptedArray<T extends { id?: string; file_path: string }>(
  currentArr: T[],
  diskArr: T[],
  orderPath: string,
  accepted: Set<string>,
): T[] {
  const orderAccepted = accepted.has(orderPath);
  const diskByPath = new Map<string, T>();
  const diskById = new Map<string, T>();
  for (const item of diskArr) {
    const p = normRelPath(item.file_path);
    if (p) diskByPath.set(p, item);
    if (item.id) diskById.set(item.id, item);
  }

  if (orderAccepted) {
    const currByPath = new Map<string, T>();
    const currById = new Map<string, T>();
    for (const item of currentArr) {
      const p = normRelPath(item.file_path);
      if (p) currByPath.set(p, item);
      if (item.id) currById.set(item.id, item);
    }
    return diskArr.map((diskItem) => {
      const p = normRelPath(diskItem.file_path);
      if (p && !accepted.has(p)) {
        const local = currByPath.get(p) ?? (diskItem.id ? currById.get(diskItem.id) : undefined);
        if (local) return local;
      }
      return diskItem;
    });
  }

  const emittedPaths = new Set<string>();
  const emittedIds = new Set<string>();
  const out: T[] = [];

  for (const currItem of currentArr) {
    const p = normRelPath(currItem.file_path);
    if (p && accepted.has(p)) {
      const diskItem = diskByPath.get(p) ?? (currItem.id ? diskById.get(currItem.id) : undefined);
      if (diskItem) {
        out.push(diskItem);
        const dp = normRelPath(diskItem.file_path);
        if (dp) emittedPaths.add(dp);
        if (diskItem.id) emittedIds.add(diskItem.id);
      }
      continue;
    }
    out.push(currItem);
    if (p) emittedPaths.add(p);
    if (currItem.id) emittedIds.add(currItem.id);
  }

  for (const diskItem of diskArr) {
    const p = normRelPath(diskItem.file_path);
    if (
      p &&
      accepted.has(p) &&
      !emittedPaths.has(p) &&
      !(diskItem.id && emittedIds.has(diskItem.id))
    ) {
      out.push(diskItem);
      emittedPaths.add(p);
      if (diskItem.id) emittedIds.add(diskItem.id);
    }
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
