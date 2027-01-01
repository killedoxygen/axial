import { useEffect, useMemo, useState } from 'preact/hooks';
import type { ContextMenuItem } from './ContextMenu';

export interface SelectionState<T> {
  selectedItems: T[];
  selectedCount: number;
  allSelected: boolean;
  isSelected: (id: string) => boolean;
  toggle: (id: string) => void;
  clear: () => void;
  selectAll: () => void;
}

export function useSelection<T>(items: T[], getId: (item: T) => string): SelectionState<T> {
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const itemIds = useMemo(() => items.map(getId), [items, getId]);
  const idSet = useMemo(() => new Set(itemIds), [itemIds]);
  const selectedItems = useMemo(
    () => items.filter((item) => selectedIds.has(getId(item))),
    [items, getId, selectedIds],
  );

  useEffect(() => {
    setSelectedIds((current) => {
      let changed = false;
      const next = new Set<string>();
      current.forEach((id) => {
        if (idSet.has(id)) {
          next.add(id);
        } else {
          changed = true;
        }
      });
      return changed ? next : current;
    });
  }, [idSet]);

  const selectedCount = selectedIds.size;
  const allSelected = itemIds.length > 0 && selectedCount === itemIds.length;

  return {
    selectedItems,
    selectedCount,
    allSelected,
    isSelected: (id) => selectedIds.has(id),
    toggle: (id) =>
      setSelectedIds((current) => {
        const next = new Set(current);
        if (next.has(id)) {
          next.delete(id);
        } else {
          next.add(id);
        }
        return next;
      }),
    clear: () => setSelectedIds(new Set()),
    selectAll: () => setSelectedIds(new Set(itemIds)),
  };
}

export function selectionToggleLabel(selected: boolean, name?: string): string {
  const action = selected ? 'Deselect' : 'Select';
  return name ? `${action} ${name}` : action;
}

export function selectionMenuItem<T>(
  selection: Pick<SelectionState<T>, 'isSelected' | 'toggle'>,
  id: string,
): ContextMenuItem {
  const selected = selection.isSelected(id);
  return {
    icon: selected ? 'x' : 'check',
    label: selected ? 'Deselect' : 'Select',
    onSelect: () => selection.toggle(id),
  };
}
