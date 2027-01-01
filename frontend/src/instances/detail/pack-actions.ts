import { uninstallContents } from '../../content/api';
import { toast } from '../../app/toast';
import { navigate } from '../../app/route';
import type { ContextMenuItem } from '../../ui/ContextMenu';
import type { AvailableUpdate } from '../../generated/AvailableUpdate';
import type { InstalledEntry } from '../../generated/InstalledEntry';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import type { InstancePackInfo } from '../../generated/InstancePackInfo';
import { confirmDeleteItems, partialFailureMessage, runResourceMutation } from './bulk-actions';
import { applyModUpdates, updateMenuLabel } from './mod-actions';
import { deletePack, turnOnShader, type PackFolder } from '../api';

export interface PackRow {
  pack: InstancePackInfo;
  entry?: InstalledEntry;
  update?: AvailableUpdate;
  /** Another pack that the game could show instead of the one that is on. */
  canTurnOn?: boolean;
}

export const PACK_NOUN: Record<PackFolder, string> = {
  resourcepacks: 'resource pack',
  shaderpacks: 'shader pack',
};

/** Managed packs go through the content queue, others are deleted directly. Folders stay. */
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
    let started = 0;
    try {
      if (managed.length > 0) {
        await uninstallContents(
          inst.id,
          managed.map((entry) => entry.canonical_id),
        );
        started += managed.length;
      }
      for (const row of local) {
        await deletePack(inst.id, folder, row.pack.name);
        started += 1;
      }
      toast(started === 1 ? `Removing ${noun}` : `Removing ${started} ${noun}s`, 'info');
    } catch (err) {
      onFailure?.();
      throw new Error(partialFailureMessage('Removal request', started, removable.length, err));
    }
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
  const items: ContextMenuItem[] = [selectionItem, { divider: true, label: '', onSelect: () => undefined }];
  const { entry, update } = row;
  if (row.canTurnOn) {
    items.push({
      icon: 'power',
      label: 'Turn on',
      onSelect: () =>
        void runResourceMutation(inst.id, 'Turn on shader pack', async () => {
          await turnOnShader(inst.id, row.pack.name);
          onRefresh();
        }),
    });
  }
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
  items.push({ icon: 'refresh', label: 'Refresh', onSelect: onRefresh });
  if (entry || !row.pack.directory) {
    items.push(
      { divider: true, label: '', onSelect: () => undefined },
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
