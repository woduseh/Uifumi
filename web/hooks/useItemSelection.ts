import { useCallback, useMemo, useState } from 'react';
import { workspaceItemKey } from '../lib/doc-diff';

interface WorkspaceItem {
  id: string;
  file_path: string;
}

function identity(items: WorkspaceItem[], item?: WorkspaceItem) {
  if (!item) return undefined;
  return {
    key: workspaceItemKey(item),
    path: item.file_path,
    id: items.some((other) => other !== item && other.id === item.id) ? undefined : item.id,
  };
}

// A save can assign a file path, and an external reload can reorder the list.
// Follow the same identity used for the editor key through both operations.
export function useItemSelection<T extends WorkspaceItem>(
  items: T[],
  initial?: () => T | undefined,
) {
  const [selected, setSelected] = useState(() => identity(items, initial?.()));
  const index = useMemo(() => {
    if (!selected) return -1;
    if (selected.path) {
      const byPath = items.findIndex((item) => item.file_path === selected.path);
      if (byPath !== -1) return byPath;
    }
    if (!selected.id) return -1;
    const byId = items.findIndex((item) => item.id === selected.id);
    if (byId === -1) return -1;
    if (
      selected.path &&
      selected.path.split('/').at(-1) !== items[byId].file_path.split('/').at(-1)
    )
      return -1;
    return items.some((item, i) => i !== byId && item.id === selected.id) ? -1 : byId;
  }, [items, selected]);
  const select = useCallback(
    (item?: T) => {
      setSelected((prev) => {
        if (prev && item && (prev.path ? prev.path === item.file_path : prev.id === item.id))
          return prev;
        return identity(items, item);
      });
    },
    [items],
  );
  return [index, select, selected?.key] as const;
}
