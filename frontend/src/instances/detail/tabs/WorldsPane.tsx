import type { JSX } from 'preact';
import { useMemo } from 'preact/hooks';
import { mediaTicketEpoch } from '../../../platform/transport';
import { Button } from '../../../ui/Atoms';
import { formatBytes, fmtRelative } from '../../../ui/format';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import { fileArtUrl } from '../../api';
import { type ResourceLoadState } from '../resources';
import { openInstanceFolder } from '../instance-actions';
import { EntryPane, type EntryView } from '../components/entries';
import { deleteWorlds, worldMenuItems } from '../world-actions';
import { resourceMutationState } from '../bulk-actions';

export function WorldsPane({
  inst,
  resources,
  onRefresh,
}: {
  inst: EnrichedInstance;
  resources: ResourceLoadState;
  onRefresh: () => void;
}): JSX.Element {
  const busy = resourceMutationState(inst.id).status === 'pending';
  const worlds = resources.data?.worlds;
  const rows = useMemo(
    () =>
      (worlds ?? []).map((world): EntryView => ({
        key: world.name,
        title: world.name,
        byline: world.note ?? (world.modified_at ? `Changed ${fmtRelative(world.modified_at)}` : undefined),
        num: world.size === undefined ? undefined : { text: formatBytes(world.size) },
        artUrl: world.note ? undefined : fileArtUrl(inst.id, 'worlds', world.name, world.modified_at),
        icon: 'globe',
      })),
    [worlds, inst.id, mediaTicketEpoch],
  );
  const openSaves = (): void => void openInstanceFolder(inst.id, 'saves');

  return (
    <EntryPane
      instanceId={inst.id}
      noun="world"
      rows={rows}
      state={resources}
      expected={resources.data?.worlds_count ?? inst.saves_count}
      onRefresh={onRefresh}
      onOpenFolder={openSaves}
      folderTip="Open saves"
      empty={{
        title: 'No worlds yet',
        hint: 'Create a world in Minecraft or copy a save into the saves folder and refresh.',
        actions: (
          <Button variant="secondary" icon="folder" onClick={openSaves}>
            Open saves folder
          </Button>
        ),
      }}
      menu={(key, selectionItem) =>
        worlds?.find((world) => world.name === key)?.note
          ? [{ icon: 'folder', label: 'Open saves folder', onSelect: openSaves }]
          : [
              selectionItem,
              { divider: true, label: '', onSelect: () => undefined },
              ...worldMenuItems(inst, key, onRefresh),
            ]
      }
      actions={(selected, clear) => [
        {
          label: 'Delete',
          icon: 'trash',
          danger: true,
          disabled: busy,
          onClick: () =>
            void deleteWorlds(
              inst,
              selected.map((view) => view.key),
              () => {
                clear();
                onRefresh();
              },
              onRefresh,
            ),
        },
      ]}
    />
  );
}
