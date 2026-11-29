import type { LorebookItem } from './types';

export type DropPosition = 'before' | 'after' | 'into';

export function reorderList<T>(
  list: readonly T[],
  fromIndex: number,
  targetIndex: number,
  position: 'before' | 'after',
): { next: T[]; insertedIndex: number } {
  if (
    fromIndex < 0 ||
    fromIndex >= list.length ||
    targetIndex < 0 ||
    targetIndex >= list.length ||
    fromIndex === targetIndex
  ) {
    return { next: [...list], insertedIndex: fromIndex };
  }
  const copy = [...list];
  const [moved] = copy.splice(fromIndex, 1);
  let dest = position === 'after' ? targetIndex + 1 : targetIndex;
  if (fromIndex < dest) dest -= 1;
  dest = Math.max(0, Math.min(copy.length, dest));
  copy.splice(dest, 0, moved);
  return { next: copy, insertedIndex: dest };
}

export function remapSelectedIndex(
  selected: number,
  fromIndex: number,
  insertedIndex: number,
): number {
  if (selected < 0 || fromIndex === insertedIndex) return selected;
  if (selected === fromIndex) return insertedIndex;
  if (fromIndex < selected && selected <= insertedIndex) return selected - 1;
  if (insertedIndex <= selected && selected < fromIndex) return selected + 1;
  return selected;
}

export function reorderLorebook(
  list: readonly LorebookItem[],
  fromIndex: number,
  targetIndex: number,
  position: DropPosition,
): { next: LorebookItem[]; insertedIndex: number } {
  if (
    fromIndex < 0 ||
    fromIndex >= list.length ||
    targetIndex < 0 ||
    targetIndex >= list.length ||
    fromIndex === targetIndex
  ) {
    return { next: [...list], insertedIndex: fromIndex };
  }

  const moving = list[fromIndex];
  const target = list[targetIndex];
  if (!moving || !target) return { next: [...list], insertedIndex: fromIndex };

  const copy = [...list];
  let updated: LorebookItem = moving;

  if (moving.mode !== 'folder') {
    if (position === 'into' && target.mode === 'folder') {
      updated = { ...moving, folder_id: target.keys || target.id };
    } else if (target.mode === 'folder' && position === 'after') {
      updated = { ...moving, folder_id: target.keys || target.id };
    } else if (target.mode === 'folder' && position === 'before') {
      updated = { ...moving, folder_id: null };
    } else if (target.mode !== 'folder') {
      updated = { ...moving, folder_id: target.folder_id ?? null };
    }
  }

  copy.splice(fromIndex, 1);
  const effectivePos = position === 'into' ? 'after' : position;
  let dest = effectivePos === 'after' ? targetIndex + 1 : targetIndex;
  if (fromIndex < dest) dest -= 1;
  dest = Math.max(0, Math.min(copy.length, dest));
  copy.splice(dest, 0, updated);
  return { next: copy, insertedIndex: dest };
}
