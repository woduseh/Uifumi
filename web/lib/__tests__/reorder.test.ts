import { describe, expect, it } from 'vitest';
import { remapSelectedIndex, reorderList, reorderLorebook } from '../reorder';
import type { LorebookItem } from '../types';

function makeFolder(id: string, name: string): LorebookItem {
  return {
    id,
    file_path: `lorebook/${name}`,
    comment: name,
    keys: id,
    secondary_keys: '',
    insert_order: 100,
    always_active: false,
    selective: false,
    use_regex: false,
    mode: 'folder',
    folder_id: null,
    position: 'before_char',
    depth: 0,
    probability: 100,
    content: '',
  };
}

function makeEntry(id: string, folderId: string | null = null): LorebookItem {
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
    folder_id: folderId,
    position: 'before_char',
    depth: 0,
    probability: 100,
    content: id,
  };
}

describe('reorder utilities', () => {
  it('reorders lists accurately for before/after and remaps selected index', () => {
    const down = reorderList(['a', 'b', 'c', 'd'], 0, 2, 'after');
    expect(down.next).toEqual(['b', 'c', 'a', 'd']);
    expect(down.insertedIndex).toBe(2);
    expect(remapSelectedIndex(0, 0, 2)).toBe(2);
    expect(remapSelectedIndex(1, 0, 2)).toBe(0);
    expect(remapSelectedIndex(3, 0, 2)).toBe(3);

    const up = reorderList(['a', 'b', 'c', 'd'], 3, 1, 'before');
    expect(up.next).toEqual(['a', 'd', 'b', 'c']);
    expect(up.insertedIndex).toBe(1);
    expect(remapSelectedIndex(2, 3, 1)).toBe(3);
  });

  it('assigns and clears folder_id when dragging lorebook entries relative to folders', () => {
    const list: LorebookItem[] = [
      makeFolder('folder:world', 'World'),
      makeEntry('city', 'folder:world'),
      makeEntry('loose', null),
    ];

    const into = reorderLorebook(list, 2, 0, 'into');
    expect(into.next.map((x) => x.id)).toEqual(['folder:world', 'loose', 'city']);
    expect(into.next[1].folder_id).toBe('folder:world');

    const beforeFolder = reorderLorebook(list, 1, 0, 'before');
    expect(beforeFolder.next.map((x) => x.id)).toEqual(['city', 'folder:world', 'loose']);
    expect(beforeFolder.next[0].folder_id).toBeNull();
  });
});
