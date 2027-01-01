import {
  checkContentUpdates,
  getInstanceContentArt,
  installContent,
  listInstanceContent,
  requiredRefusal,
  uninstallContents,
} from '../../content/api';
import { deleteMod, setModEnabled as setModEnabledCommand } from '../api';
import { showInstallNotice } from '../../install/queue';
import { toast, errMessage } from '../../app/toast';
import { showChoice, showConfirm } from '../../ui/Dialog';
import { navigate } from '../../app/route';
import type { ContextMenuItem } from '../../ui/ContextMenu';
import type { AvailableUpdate } from '../../generated/AvailableUpdate';
import type { InstalledEntry } from '../../generated/InstalledEntry';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import type { InstanceModInfo } from '../../generated/InstanceModInfo';
import type { ResolutionSelection } from '../../generated/ResolutionSelection';
import {
  type Ask,
  confirmDeleteItems,
  partialFailureMessage,
  runBulkMutation,
  runResourceMutation,
} from './bulk-actions';
import {
  beginModProvenanceRefresh,
  cacheModProvenance,
  cachedModProvenance,
  forgetUpdateCheck,
  isCurrentModProvenanceRefresh,
  type ModProvenance,
} from './mod-provenance-cache';
import { versionLabel, versionText } from './version-label';

type ModFile = Pick<InstanceModInfo, 'name' | 'enabled'>;

export { cachedModProvenance, type ModProvenance } from './mod-provenance-cache';

/** How long the provider's answer about updates counts for the same versions of the same content. */
const UPDATES_LAST_MS = 15 * 60_000;

/**
 * Names come with the list. Pictures and updates follow when they arrive. What was last found
 * stays until then.
 */
export async function fetchModProvenance(instanceId: string, gameVersionId: string): Promise<void> {
  const generation = beginModProvenanceRefresh(instanceId);
  const publish = (provenance: ModProvenance | null): void => {
    if (!provenance || !isCurrentModProvenanceRefresh(instanceId, generation)) return;
    cacheModProvenance(instanceId, provenance);
  };
  const change = (part: Partial<ModProvenance>): void => {
    const last = cachedModProvenance(instanceId);
    publish(last && { ...last, ...part });
  };
  change({ updateError: undefined });
  const content = await listInstanceContent(instanceId);
  const managed = content.entries;
  const known = cachedModProvenance(instanceId);
  const art = known?.art ?? new Map<string, string | null>();
  publish({
    entries: new Map(managed.filter((entry) => entry.kind === 'mod').map((entry) => [entry.filename, entry])),
    managed,
    packs: content.packs ?? [],
    updates: known?.updates ?? new Map(),
    checked: known?.checked,
    art,
  });

  const findArt = async (): Promise<void> => {
    if (managed.every((entry) => art.has(entry.canonical_id))) return;
    const found = new Map((await getInstanceContentArt(instanceId)).art.map((item) => [item.canonical_id, item.url]));
    change({ art: new Map(managed.map(({ canonical_id: id }) => [id, found.get(id) ?? null])) });
  };
  const findUpdates = async (): Promise<void> => {
    const versions = managed.map((entry) => [entry.canonical_id, entry.version_id]);
    const about = JSON.stringify([gameVersionId, versions, content.packs]);
    const checked = known?.checked;
    if (checked?.about === about && Date.now() - checked.at < UPDATES_LAST_MS) return;
    try {
      const { updates, complete } = await checkContentUpdates(instanceId);
      change({
        updates: new Map(updates.map((update) => [update.canonical_id, update])),
        checked: complete ? { about, at: Date.now() } : undefined,
      });
    } catch (err) {
      change({
        updates: new Map(),
        updateError: `Could not check mod updates: ${errMessage(err)}`,
        checked: undefined,
      });
    }
  };
  // Without an answer about pictures, rows keep the glyph of their kind.
  await Promise.all([findArt().catch(() => undefined), findUpdates()]);
}

/** The update for a managed file, unless it was found for a version the file has since left. */
export function updateFor(
  provenance: ModProvenance | null,
  entry: InstalledEntry | undefined,
): AvailableUpdate | undefined {
  const update = entry && provenance?.updates.get(entry.canonical_id);
  return update && update.current_version_id === entry.version_id ? update : undefined;
}

/** Where a row's picture comes from: the file itself, or else the page of the project it belongs to. */
export function artFor(
  provenance: ModProvenance | null,
  entry: InstalledEntry | undefined,
  own: string | undefined,
): string | undefined {
  return own ?? (entry && provenance?.art.get(entry.canonical_id)) ?? undefined;
}

/** "Update to 0.7.3", in the words a row uses for that version. */
export function updateMenuLabel(inst: EnrichedInstance, update: AvailableUpdate): string {
  const game = inst.version_display.minecraft_label;
  return `Update to ${versionText(versionLabel(update.latest_version_number, game, update.latest_channel))}`;
}

/** Updates "Update all" applies. Modpack members stay coupled to their pack:
 * a newer member can need a newer loader or pack-mate than the pack ships. */
export function bulkModUpdates(updates: AvailableUpdate[]): AvailableUpdate[] {
  return updates.filter((update) => !update.pack);
}

export async function applyModUpdates(inst: EnrichedInstance, requested: AvailableUpdate[]): Promise<void> {
  const updates = requested.length === 1 ? requested : bulkModUpdates(requested);
  if (updates.length === 0) return;
  const member = updates.length === 1 ? updates[0]!.pack : undefined;
  if (member) {
    const name = updates[0]!.title ?? 'This mod';
    const confirmed = await showConfirm(
      "Updating it on its own may break the pack, and the pack's next update may replace it.",
      { title: `${name} came with ${member.title ?? 'this modpack'}`, confirmText: 'Update anyway' },
    );
    if (!confirmed) return;
  }
  await installModVersions(
    inst,
    updates.map((update) => ({
      canonical_id: update.canonical_id,
      kind: update.kind,
      version_id: update.latest_version_id,
    })),
    updates.length === 1 ? `${updates[0]!.title ?? 'mod'} update queued` : `${updates.length} mod updates queued`,
  );
}

export async function installModVersions(
  inst: EnrichedInstance,
  versions: ResolutionSelection[],
  done: string,
): Promise<void> {
  await runResourceMutation(inst.id, 'Queue mod updates', async () => {
    showInstallNotice(await installContent(inst.id, versions));
    toast(done, 'info');
  });
}

function contentName(entry: { title?: string; filename?: string; canonical_id: string }): string {
  return entry.title ?? entry.filename ?? entry.canonical_id;
}

function names(values: string[]): string {
  if (values.length <= 1) return values[0] ?? '';
  if (values.length > 3) return `${values.slice(0, 3).join(', ')} and ${values.length - 3} more`;
  return `${values.slice(0, -1).join(', ')} and ${values[values.length - 1]}`;
}

/** Enabled content outside `removing` that needs it, from a fresh listing. */
async function dependentsOf(inst: EnrichedInstance, removing: InstalledEntry[]): Promise<InstalledEntry[]> {
  const listed = (await listInstanceContent(inst.id)).entries;
  const ids = new Set(removing.map((entry) => entry.canonical_id));
  const needed = new Set(
    listed.filter((entry) => ids.has(entry.canonical_id)).flatMap((entry) => entry.required_by ?? []),
  );
  return listed.filter((entry) => needed.has(entry.canonical_id) && !ids.has(entry.canonical_id));
}

/** Asks whether these go, and with them the content that needs them. Resolves to all managed entries to remove, or
 * null when the person keeps everything. */
async function confirmRemoval(
  inst: EnrichedInstance,
  removing: InstalledEntry[],
  count: number,
  message: string,
): Promise<InstalledEntry[] | null> {
  const dependents = removing.length > 0 ? await dependentsOf(inst, removing) : [];
  if (dependents.length === 0)
    return (await confirmDeleteItems({ count, itemLabel: 'mod', message })) ? removing : null;
  const target = removing.length === 1 ? contentName(removing[0]!) : `these ${removing.length} mods`;
  const total = removing.length + dependents.length;
  const choice = await showChoice<'all'>(
    `${names(dependents.map(contentName))} ${dependents.length === 1 ? 'depends' : 'depend'} on it and will stop working.`,
    [{ value: 'all', label: total === 2 ? 'Remove both' : `Remove all ${total}`, variant: 'danger' }],
    { title: `Other mods need ${target}` },
  );
  return choice === 'all' ? [...removing, ...dependents] : null;
}

export async function removeManagedMod(inst: EnrichedInstance, entry: InstalledEntry): Promise<void> {
  await runResourceMutation(inst.id, 'Remove mod', async (ask) => {
    const message = `Remove "${entry.title ?? entry.filename}" from this instance. This deletes the file.`;
    const removing = await ask(() => confirmRemoval(inst, [entry], 1, message));
    if (!removing) return;
    const ids = removing.map((mod) => mod.canonical_id);
    showInstallNotice(await uninstallContents(inst.id, ids));
    toast(removing.length === 1 ? 'Removing mod' : `Removing ${removing.length} mods`, 'info');
  });
}

/** False if the person keeps it enabled. */
async function disableMod(inst: EnrichedInstance, mod: ModFile, title: string, ask: Ask): Promise<boolean> {
  try {
    await setModEnabledCommand(inst.id, mod.name, false, false);
    return true;
  } catch (err) {
    const refusal = requiredRefusal(err);
    if (!refusal) throw err;
    const dependents = refusal.required_by.map(contentName);
    const total = dependents.length + 1;
    const choice = await ask(() =>
      showChoice<'all'>(
        `Disabling ${title} will break ${dependents.length === 1 ? dependents[0] : `${dependents.length} other mods`}. ${
          total === 2 ? 'Disable both?' : `Disable all ${total}?`
        }`,
        [{ value: 'all', label: total === 2 ? 'Disable both' : `Disable all ${total}`, variant: 'primary' }],
        { title: refusal.error.replace(/\.$/, '') },
      ),
    );
    if (choice !== 'all') return false;
    await setModEnabledCommand(inst.id, mod.name, false, true);
    return true;
  }
}

export async function setModEnabled(
  inst: EnrichedInstance,
  mod: ModFile,
  onDone: () => void,
  title = mod.name,
): Promise<void> {
  await runResourceMutation(inst.id, mod.enabled ? 'Disable mod' : 'Enable mod', async (ask) => {
    if (mod.enabled) {
      if (!(await disableMod(inst, mod, title, ask))) return;
    } else {
      await setModEnabledCommand(inst.id, mod.name, true, false);
    }
    toast(!mod.enabled ? 'Mod enabled' : 'Mod disabled');
    onDone();
  });
}

/**
 * Dependents first. Whatever needs a dependent needs its dependency too, so the
 * mod with fewer dependents goes first.
 */
async function disableOrder(inst: EnrichedInstance, mods: ModFile[]): Promise<ModFile[]> {
  if (mods.length < 2) return mods;
  const listed = await listInstanceContent(inst.id).catch(() => null);
  if (!listed) return mods;
  const dependents = new Map(listed.entries.map((entry) => [entry.filename, entry.required_by?.length ?? 0]));
  const count = (mod: ModFile): number => dependents.get(modBaseName(mod.name)) ?? 0;
  return [...mods].sort((left, right) => count(left) - count(right));
}

export async function setModsEnabled(
  inst: EnrichedInstance,
  mods: ModFile[],
  enabled: boolean,
  onDone: () => void,
  onFailure?: () => void,
): Promise<void> {
  const changed = mods.filter((mod) => mod.enabled !== enabled);
  if (changed.length === 0) {
    toast(enabled ? 'Selected mods are already enabled' : 'Selected mods are already disabled', 'info');
    return;
  }
  const ordered = enabled ? changed : await disableOrder(inst, changed);
  await runResourceMutation(inst.id, enabled ? 'Enable mods' : 'Disable mods', () =>
    runBulkMutation({
      items: ordered,
      action: (mod) => setModEnabledCommand(inst.id, mod.name, enabled, false),
      success: (count) => `${count === 1 ? 'Mod' : `${count} mods`} ${enabled ? 'enabled' : 'disabled'}`,
      partial: (done, total, err) => partialFailureMessage('Update', done, total, err),
      onDone,
      onFailure,
    }),
  );
}

export async function deleteMods(
  inst: EnrichedInstance,
  mods: InstanceModInfo[],
  onDone: () => void,
  managedEntries: ReadonlyMap<string, InstalledEntry> = new Map(),
  onFailure?: () => void,
): Promise<void> {
  if (mods.length === 0) return;
  await runResourceMutation(inst.id, 'Delete mods', async (ask) => {
    const removals = mods.map((mod) => ({
      mod,
      entry: managedEntries.get(modBaseName(mod.name)),
    }));
    const message =
      mods.length === 1
        ? `Remove "${mods[0]!.name}" from this instance. This deletes the file.`
        : `Remove ${mods.length} mods from this instance. This deletes the files.`;
    const chosen = removals.flatMap(({ entry }) => (entry ? [entry] : []));
    const managed = await ask(() => confirmRemoval(inst, chosen, mods.length, message));
    if (!managed) return;
    const unmanaged = removals.flatMap(({ mod, entry }) => (entry ? [] : [mod]));
    await requestRemovals(inst, 'mod', managed, unmanaged, (mod) => deleteMod(inst.id, mod.name), onFailure);
    onDone();
  });
}

/** Managed files go through the content queue, the player's own are deleted directly. */
export async function requestRemovals<T>(
  inst: EnrichedInstance,
  noun: string,
  managed: InstalledEntry[],
  local: T[],
  deleteLocal: (file: T) => Promise<unknown>,
  onFailure?: () => void,
): Promise<void> {
  let started = 0;
  try {
    if (managed.length > 0) {
      await uninstallContents(
        inst.id,
        managed.map((entry) => entry.canonical_id),
      );
      started += managed.length;
    }
    for (const file of local) {
      await deleteLocal(file);
      started += 1;
    }
    toast(started === 1 ? `Removing ${noun}` : `Removing ${started} ${noun}s`, 'info');
  } catch (err) {
    onFailure?.();
    throw new Error(partialFailureMessage('Removal request', started, managed.length + local.length, err));
  }
}

export function modMenuItems(
  inst: EnrichedInstance,
  mod: InstanceModInfo,
  onRefresh: () => void,
  selectionItem: ContextMenuItem,
  provenance?: { entry?: InstalledEntry; update?: AvailableUpdate },
): ContextMenuItem[] {
  const entry = provenance?.entry;
  const update = provenance?.update;
  const items: ContextMenuItem[] = [selectionItem, { divider: true }];
  if (update) {
    items.push({
      icon: 'arrow-up',
      label: updateMenuLabel(inst, update),
      onSelect: () => void applyModUpdates(inst, [update]),
    });
  }
  items.push({
    icon: mod.enabled ? 'power' : 'play',
    label: mod.enabled ? 'Disable' : 'Enable',
    onSelect: () => void setModEnabled(inst, mod, onRefresh, entry?.title),
  });
  if (entry) {
    items.push({
      icon: 'compass',
      label: 'View in Discover',
      onSelect: () => navigate({ name: 'content', id: entry.canonical_id, target: inst.id }),
    });
  }
  items.push(
    {
      icon: 'refresh',
      label: 'Refresh',
      onSelect: () => {
        forgetUpdateCheck(inst.id);
        onRefresh();
      },
    },
    { divider: true },
    entry
      ? { icon: 'trash', label: 'Remove', onSelect: () => void removeManagedMod(inst, entry), danger: true }
      : {
          icon: 'trash',
          label: 'Delete',
          onSelect: () => void deleteMods(inst, [mod], onRefresh, undefined, onRefresh),
          danger: true,
        },
  );
  return items;
}

/** Disk name of a mod without its `.disabled` suffix; the manifest keys mods by
 * this enabled-state base name. */
export function modBaseName(name: string): string {
  return name.toLowerCase().endsWith('.disabled') ? name.slice(0, -'.disabled'.length) : name;
}
