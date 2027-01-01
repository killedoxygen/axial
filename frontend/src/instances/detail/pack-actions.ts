import { toast } from '../../app/toast';
import { navigate } from '../../app/route';
import type { ContextMenuItem } from '../../ui/ContextMenu';
import type { AvailableUpdate } from '../../generated/AvailableUpdate';
import type { InstalledEntry } from '../../generated/InstalledEntry';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import type { InstancePackInfo } from '../../generated/InstancePackInfo';
import { forgetUpdateCheck } from './mod-provenance-cache';
import { confirmDeleteItems, runResourceMutation } from './bulk-actions';
import { applyModUpdates, requestRemovals, updateMenuLabel } from './mod-actions';
import { deletePack, type PackFolder } from '../api';

export interface PackRow {
  pack: InstancePackInfo;
  entry?: InstalledEntry;
  update?: AvailableUpdate;
}

export const PACK_NOUN: Record<PackFolder, string> = {
  resourcepacks: 'resource pack',
  shaderpacks: 'shader pack',
};

/** Folders stay. */
export async function removePacks(
  inst: EnrichedInstance,
  folder: PackFolder,
  rows: PackRow[],
  onDone: () => void,
  onFailure?: () => void,
): Promise<void> {
  const noun = PACK_NOUN[folder];
  const removable = rows.filter((row) => row.entry || !row.pack.directory);
  if (removable.length < rows.length) {
    toast('Unpacked folders are kept. Remove them from the folder itself.', 'info');
  }
  if (removable.length === 0) return;
  await runResourceMutation(inst.id, `Remove ${noun}s`, async (ask) => {
    const confirmed = await ask(() =>
      confirmDeleteItems({
        count: removable.length,
        itemLabel: noun,
        message:
          removable.length === 1
            ? `Remove "${removable[0]!.entry?.title ?? removable[0]!.pack.name}" from this instance.`
            : `Remove ${removable.length} ${noun}s from this instance.`,
      }),
    );
    if (!confirmed) return;
    const managed = removable.flatMap((row) => (row.entry ? [row.entry] : []));
    const local = removable.filter((row) => !row.entry);
    await requestRemovals(inst, noun, managed, local, (row) => deletePack(inst.id, folder, row.pack.name), onFailure);
    onDone();
  });
}

export function packMenuItems(
  inst: EnrichedInstance,
  folder: PackFolder,
  row: PackRow,
  onRefresh: () => void,
  selectionItem: ContextMenuItem,
): ContextMenuItem[] {
  const items: ContextMenuItem[] = [selectionItem, { divider: true }];
  const { entry, update } = row;
  if (update) {
    items.push({
      icon: 'arrow-up',
      label: updateMenuLabel(inst, update),
      onSelect: () => void applyModUpdates(inst, [update]),
    });
  }
  if (entry) {
    items.push({
      icon: 'compass',
      label: 'View in Discover',
      onSelect: () => navigate({ name: 'content', id: entry.canonical_id, target: inst.id }),
    });
  }
  items.push({
    icon: 'refresh',
    label: 'Refresh',
    onSelect: () => {
      forgetUpdateCheck(inst.id);
      onRefresh();
    },
  });
  if (entry || !row.pack.directory) {
    items.push(
      { divider: true },
      {
        icon: 'trash',
        label: 'Remove',
        danger: true,
        onSelect: () => void removePacks(inst, folder, [row], onRefresh, onRefresh),
      },
    );
  }
  return items;
}
