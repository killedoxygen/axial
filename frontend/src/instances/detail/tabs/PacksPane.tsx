import type { JSX } from 'preact';
import { useEffect, useMemo, useState } from 'preact/hooks';
import { mediaTicketEpoch } from '../../../platform/transport';
import { Button, Notice } from '../../../ui/Atoms';
import { navigate } from '../../../app/route';
import { showKind } from '../../../discover/state';
import { getShaderSupport } from '../../../content/api';
import { ContentAction } from '../../../discover/ContentAction';
import { InstallConflictSheet, useInstallFlow } from '../../../discover/install-flow';
import { gameLabel, NO_SHADERS } from '../../../discover/shared';
import type { ShaderSupport } from '../../../generated/ShaderSupport';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import { fileArtUrl, type PackFolder } from '../../api';
import { useListing, useModProvenance } from '../listings';
import type { InstancePackInfo } from '../../../generated/InstancePackInfo';
import { openInstanceFolder } from '../instance-actions';
import { EntryPane, compareEntries, fileDisplayName, type EntryView } from '../components/entries';
import { packMembership } from '../components/pack-origin';
import { resourceMutationState } from '../bulk-actions';
import { applyModUpdates, artFor, setModsEnabled, updateFor } from '../mod-actions';
import { PACK_NOUN, packMenuItems, removePacks, type PackRow } from '../pack-actions';
import { updateLabel } from '../version-label';

const KIND = { resourcepacks: 'resource_pack', shaderpacks: 'shader_pack' } as const;

const EMPTY_HINT: Record<PackFolder, string> = {
  resourcepacks:
    'Find resource packs in Discover, or drop .zip files into the folder. Turn them on in game from Options.',
  shaderpacks: 'Find shaders in Discover, or drop .zip files into the folder.',
};

export function PacksPane({
  inst,
  folder,
  listing,
}: {
  inst: EnrichedInstance;
  folder: PackFolder;
  listing: ReturnType<typeof useListing<InstancePackInfo[]>>;
}): JSX.Element {
  const noun = PACK_NOUN[folder];
  const [stamp, setStamp] = useState(0);
  // Read again when the tab opens: files may have been put into the folder since the page did.
  useEffect(() => listing.refresh(), []);
  const { provenance } = useModProvenance(inst.id, stamp);
  const busy = resourceMutationState(inst.id).status === 'pending';
  const shaders = useListing(inst.id, `${folder}/support`, () =>
    folder === 'shaderpacks' ? getShaderSupport(inst.id) : Promise.resolve(null),
  );
  const support = shaders.data;
  const on = support?.state === 'runs' ? support.on : undefined;

  const refresh = (): void => {
    setStamp((value) => value + 1);
    listing.refresh();
    shaders.refresh();
  };

  const game = inst.version_display.minecraft_label;
  const { rows, byKey } = useMemo(() => {
    const byKey = new Map<string, PackRow>();
    const membership = packMembership(provenance?.packs ?? []);
    const managed = new Map(
      (provenance?.managed ?? [])
        .filter((entry) => entry.kind === KIND[folder])
        .map((entry) => [entry.filename, entry]),
    );
    const rows = (listing.data ?? []).map((pack): EntryView => {
      const base = pack.name.replace(/\.disabled$/i, '');
      const entry = pack.directory ? undefined : managed.get(base);
      const update = updateFor(provenance, entry);
      const canTurnOn = support?.state === 'runs' && pack.enabled && pack.name !== on;
      byKey.set(pack.name, { pack, entry, update, canTurnOn });
      return {
        key: pack.name,
        title: entry?.title ?? fileDisplayName(pack.name),
        fileName: pack.name,
        byline: pack.metadata.description,
        artUrl: artFor(
          provenance,
          entry,
          folder === 'resourcepacks' && pack.metadata.icon
            ? fileArtUrl(inst.id, folder, pack.name, pack.modified_at)
            : undefined,
        ),
        icon: folder === 'resourcepacks' ? 'image' : 'palette',
        pack: membership.get(`${folder}/${base}`),
        disabled: !pack.enabled,
        on: pack.name === on,
        folder: pack.directory,
        update: update && updateLabel(update.latest_version_number, game, update.latest_channel),
      };
    });
    return { rows: rows.sort(compareEntries), byKey };
  }, [listing.data, provenance, folder, game, inst.id, mediaTicketEpoch, support]);

  const pending = useMemo(() => [...byKey.values()].flatMap((row) => (row.update ? [row.update] : [])), [byKey]);
  const openFolder = (): void => void openInstanceFolder(inst.id, folder);
  const browse = (): void => {
    showKind(KIND[folder]);
    navigate({ name: 'discover', target: inst.id });
  };

  return (
    <EntryPane
      instanceId={inst.id}
      noun={noun}
      rows={rows}
      state={listing}
      onRefresh={refresh}
      onOpenFolder={openFolder}
      updates={{
        count: pending.length,
        all: () => void applyModUpdates(inst, pending),
        one: (key) => {
          const update = byKey.get(key)?.update;
          if (update) void applyModUpdates(inst, [update]);
        },
      }}
      tools={
        <Button icon="plus" onClick={browse}>
          Add {noun}s
        </Button>
      }
      empty={{
        title: `No ${noun}s in this instance`,
        hint: support?.state === 'missing' ? NO_SHADERS : EMPTY_HINT[folder],
        actions: (
          <>
            <Button variant="secondary" icon="compass" onClick={browse}>
              Browse Discover
            </Button>
            <Button variant="secondary" icon="folder" onClick={openFolder}>
              Open folder
            </Button>
          </>
        ),
      }}
      menu={(key, selectionItem) => {
        const row = byKey.get(key);
        return row ? packMenuItems(inst, folder, row, refresh, selectionItem) : [];
      }}
      actions={(selected, clear) => [
        {
          label: 'Remove',
          icon: 'trash',
          danger: true,
          disabled: busy,
          onClick: () =>
            void removePacks(
              inst,
              folder,
              selected.flatMap((view) => byKey.get(view.key) ?? []),
              () => {
                clear();
                refresh();
              },
              refresh,
            ),
        },
      ]}
    >
      {rows.length > 0 && support && <ShaderNotice inst={inst} support={support} onDone={refresh} />}
    </EntryPane>
  );
}

/** Why none of the shader packs shows in the game, and what changes that. */
function ShaderNotice({
  inst,
  support,
  onDone,
}: {
  inst: EnrichedInstance;
  support: ShaderSupport;
  onDone: () => void;
}): JSX.Element | null {
  const flow = useInstallFlow(inst.id);
  if (support.state === 'runs') return null;
  if (support.state === 'missing') {
    return <Notice title={`No shaders for ${gameLabel(inst)}`}>{NO_SHADERS}</Notice>;
  }
  if (support.state === 'disabled') {
    const { name, title } = support;
    return (
      <Notice
        title={`Shaders need ${title}, which is disabled`}
        actions={
          <Button icon="play" onClick={() => void setModsEnabled(inst, [{ name, enabled: false }], true, onDone)}>
            Enable {title}
          </Button>
        }
      />
    );
  }
  const { canonical_id, title, loader_key } = support;
  return (
    <>
      <Notice
        title={`Shaders need ${title}`}
        actions={
          <ContentAction
            item={{ canonical_id, title, kind: 'mod', loaders: [loader_key ?? inst.version_display.loader_key] }}
            instance={inst}
            flow={flow}
          />
        }
      />
      <InstallConflictSheet flow={flow} />
    </>
  );
}
