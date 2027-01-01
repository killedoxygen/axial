import type { JSX } from 'preact';
import { useMemo, useRef, useState } from 'preact/hooks';
import { mediaTicketEpoch } from '../../../platform/transport';
import { Button, IconButton, Notice } from '../../../ui/Atoms';
import { SelectField } from '../../../ui/Select';
import { navigate } from '../../../app/route';
import { faultOf } from '../../../activity/state';
import type { AvailableUpdate } from '../../../generated/AvailableUpdate';
import type { InstalledEntry } from '../../../generated/InstalledEntry';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { InstanceModInfo } from '../../../generated/InstanceModInfo';
import {
  modBaseName,
  applyModUpdates,
  artFor,
  bulkModUpdates,
  deleteMods,
  modMenuItems,
  setModsEnabled,
  updateFor,
} from '../mod-actions';
import { fetchModMetadata, type LoadState, type ResourceLoadState } from '../resources';
import { fileArtUrl } from '../../api';
import { useListing, useModProvenance } from '../listings';
import { openInstanceFolder } from '../instance-actions';
import { EntryPane, compareEntries, fileDisplayName, type EntryView } from '../components/entries';
import { SearchWall } from '../components/fault';
import { packMembership } from '../components/pack-origin';
import { useModImport } from '../components/mod-import';
import { resourceMutationState } from '../bulk-actions';
import { updateLabel, versionLabel } from '../version-label';

type ModFilter = 'all' | 'enabled' | 'disabled' | 'updates';

const FILTERS: Record<Exclude<ModFilter, 'all'>, (view: EntryView) => boolean> = {
  enabled: (view) => !view.disabled,
  disabled: (view) => view.disabled === true,
  updates: (view) => view.update !== undefined,
};

interface ModRow {
  mod: InstanceModInfo;
  entry?: InstalledEntry;
  update?: AvailableUpdate;
}

const WAITING: LoadState<never> = { status: 'loading', data: null };

export function ModsPane({
  inst,
  resources,
  onRefresh,
}: {
  inst: EnrichedInstance;
  resources: ResourceLoadState;
  onRefresh: () => void;
}): JSX.Element {
  const busy = resourceMutationState(inst.id).status === 'pending';
  const [filter, setFilter] = useState<ModFilter>('all');
  const [stamp, setStamp] = useState(0);
  const { provenance, error: provenanceError } = useModProvenance(inst, stamp);
  // Without it, rows show filenames.
  const metadata = useListing(inst.id, 'mods/metadata', () => fetchModMetadata(inst.id));
  const dropSurfaceRef = useRef<HTMLDivElement | null>(null);
  const modImport = useModImport(inst.id, dropSurfaceRef, onRefresh);

  const refreshAll = (): void => {
    setStamp((value) => value + 1);
    metadata.refresh();
    onRefresh();
  };

  // A row is named by its install record, then its jar, then its file. The list waits for the first two so no
  // row is renamed, and so moved, once it is on screen.
  const named =
    (metadata.data !== null || metadata.status !== 'loading') && (provenance !== null || provenanceError !== '');
  const mods = resources.data?.mods;
  const refusal = resources.status === 'ready' ? resources.data.mods_error : undefined;
  const listing: LoadState<unknown> = refusal ? { status: 'error', data: resources.data, error: refusal } : resources;
  const unmanaged = resources.data?.unmanaged_mods ?? [];
  const game = inst.version_display.minecraft_label;
  const { rows, byKey } = useMemo(() => {
    const byKey = new Map<string, ModRow>();
    const membership = packMembership(provenance?.packs ?? []);
    const rows = (named ? (mods ?? []) : []).map((mod): EntryView => {
      const base = modBaseName(mod.name);
      const entry = provenance?.entries.get(base);
      const update = updateFor(provenance, entry);
      const details = metadata.data?.get(mod.name);
      const num = details?.version ? versionLabel(details.version, game) : undefined;
      byKey.set(mod.name, { mod, entry, update });
      return {
        key: mod.name,
        title: entry?.title ?? details?.title ?? fileDisplayName(mod.name),
        fileName: mod.name,
        byline: details?.authors.join(', ') || undefined,
        num,
        artUrl: artFor(
          provenance,
          entry,
          details?.icon ? fileArtUrl(inst.id, 'mods', mod.name, mod.modified_at) : undefined,
        ),
        icon: 'puzzle',
        pack: membership.get(`mods/${base}`),
        disabled: !mod.enabled,
        hint: mod.has_disabled_twin ? 'The mods folder also has a disabled file with this name' : undefined,
        update: update && updateLabel(update.latest_version_number, game, update.latest_channel, num),
      };
    });
    return { rows: rows.sort(compareEntries), byKey };
  }, [named, mods, metadata.data, provenance, game, inst.id, mediaTicketEpoch]);

  const pending = useMemo(() => [...byKey.values()].flatMap((row) => (row.update ? [row.update] : [])), [byKey]);
  const bulkUpdates = bulkModUpdates(pending);
  const packKept = pending.length - bulkUpdates.length;
  const packTitle = pending.find((update) => update.pack)?.pack?.title ?? 'the modpack';
  const browse = (): void => navigate({ name: 'discover', target: inst.id });
  const openFolder = (): void => void openInstanceFolder(inst.id, 'mods');

  const search = faultOf(inst.id)?.state;
  if (search?.kind === 'searching') {
    return (
      <div class="cp-pane">
        <SearchWall rows={rows} left={search.left} />
      </div>
    );
  }

  return (
    <EntryPane
      instanceId={inst.id}
      noun="mod"
      rows={rows}
      state={listing.status === 'ready' && !named ? WAITING : listing}
      expected={resources.data?.mods.length}
      onRefresh={refreshAll}
      onOpenFolder={openFolder}
      filter={
        <SelectField
          value={filter}
          onChange={setFilter}
          options={[
            { value: 'all', label: 'All mods' },
            { value: 'enabled', label: 'Enabled' },
            { value: 'disabled', label: 'Disabled' },
            { value: 'updates', label: 'Updates' },
          ]}
          ariaLabel="Filter mods"
        />
      }
      shown={filter === 'all' ? undefined : FILTERS[filter]}
      updates={{
        count: bulkUpdates.length,
        note:
          packKept > 0
            ? `${packKept} more came with ${packTitle} and ${packKept === 1 ? 'stays' : 'stay'} with it`
            : undefined,
        all: () => void applyModUpdates(inst, bulkUpdates),
        one: (key) => {
          const update = byKey.get(key)?.update;
          if (update) void applyModUpdates(inst, [update]);
        },
      }}
      tools={
        <>
          <IconButton icon="archive" tooltip="Add jar files" disabled={modImport.busy} onClick={modImport.pick} />
          <Button icon="plus" onClick={browse}>
            Add mods
          </Button>
        </>
      }
      note={provenanceError || provenance?.updateError}
      empty={{
        title: 'No mods installed in this instance',
        hint: modImport.dropActive
          ? 'Drop to add.'
          : `Browse Discover to add mods that fit ${inst.version_display.summary_label}, or add jar files from your computer.`,
        actions: (
          <>
            <Button variant="secondary" icon="compass" onClick={browse}>
              Browse Discover
            </Button>
            <Button variant="secondary" icon="archive" disabled={modImport.busy} onClick={modImport.pick}>
              Add jar files
            </Button>
            <Button variant="secondary" icon="folder" onClick={openFolder}>
              Open folder
            </Button>
          </>
        ),
      }}
      menu={(key, selectionItem) => {
        const row = byKey.get(key);
        return row ? modMenuItems(inst, row.mod, refreshAll, selectionItem, row) : [];
      }}
      actions={(selected, clear) => {
        const chosen = selected.flatMap((view) => byKey.get(view.key)?.mod ?? []);
        const clearAndRefresh = (): void => {
          clear();
          refreshAll();
        };
        return [
          {
            label: 'Enable',
            icon: 'play',
            disabled: busy || chosen.every((mod) => mod.enabled),
            onClick: () => void setModsEnabled(inst, chosen, true, clearAndRefresh, refreshAll),
          },
          {
            label: 'Disable',
            icon: 'power',
            disabled: busy || chosen.every((mod) => !mod.enabled),
            onClick: () => void setModsEnabled(inst, chosen, false, clearAndRefresh, refreshAll),
          },
          {
            label: 'Delete',
            icon: 'trash',
            danger: true,
            disabled: busy,
            onClick: () => void deleteMods(inst, chosen, clearAndRefresh, provenance?.entries, refreshAll),
          },
        ];
      }}
      surface={{
        ref: dropSurfaceRef,
        'data-drop-state': modImport.dropActive ? 'active' : 'idle',
        ...modImport.dropHandlers,
      }}
    >
      {modImport.input}
      {unmanaged.length > 0 && (
        <Notice tone="warn" title={`Axial can't change ${unmanaged.join(', ')}`}>
          Links stay as they are, and so do files whose names differ only in upper and lower case.
        </Notice>
      )}
    </EntryPane>
  );
}
