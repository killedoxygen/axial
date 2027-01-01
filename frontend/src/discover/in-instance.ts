import { computed, effect, signal } from '@preact/signals';
import { contentRevision } from '../content/activity';
import { getShaderSupport, listInstanceContent } from '../content/api';
import { LOADER_LABELS } from '../create/defaults';
import type { ContentKind } from '../generated/ContentKind';
import type { ContentVersion } from '../generated/ContentVersion';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { InstallItem } from '../generated/InstallItem';
import type { InstallState } from '../generated/InstallState';
import type { ShaderSupport } from '../generated/ShaderSupport';
import { activeDownload, downloadQueue } from '../install/queue';
import { tagLabel, usesLoaderFilter } from './shared';
import { targetInstance } from './state';

/** The version of each project the target instance has, read again whenever content changes. */
const held = signal<{ instanceId: string; versions: ReadonlyMap<string, string> } | null>(null);
/** What shaders need in the target instance, as soon as that is known. */
const shaders = signal<{ instanceId: string; support: ShaderSupport } | null>(null);
const targetId = computed(() => targetInstance.value?.id);

effect(() => {
  const instanceId = targetId.value;
  void contentRevision.value;
  if (!instanceId) return undefined;
  let isCurrent = true;
  listInstanceContent(instanceId).then(
    ({ entries }) => {
      if (!isCurrent) return;
      held.value = { instanceId, versions: new Map(entries.map((entry) => [entry.canonical_id, entry.version_id])) };
    },
    () => undefined,
  );
  getShaderSupport(instanceId).then(
    (support) => {
      if (isCurrent) shaders.value = { instanceId, support };
    },
    () => undefined,
  );
  return () => {
    isCurrent = false;
  };
});

/** How far a project is on its way into the instance, or null when nothing brings it there. */
export function standing(
  instance: EnrichedInstance | null,
  item: { canonical_id: string; install_state?: InstallState },
  versionId?: string,
): 'installed' | 'installing' | 'queued' | null {
  if (!instance) return null;
  const brings = ({ content }: InstallItem): boolean =>
    content?.instance_id === instance.id &&
    content.action.kind === 'install' &&
    content.action.selections.some(
      (pick) => pick.canonical_id === item.canonical_id && (!versionId || pick.version_id === versionId),
    );
  if (activeDownload.value && brings(activeDownload.value.item)) return 'installing';
  if (downloadQueue.value.items.some((queued) => brings(queued.install_item))) return 'queued';
  const versions = held.value?.instanceId === instance.id ? held.value.versions : null;
  if (versionId) return versions?.get(item.canonical_id) === versionId ? 'installed' : null;
  return (versions ? versions.has(item.canonical_id) : item.install_state === 'installed') ? 'installed' : null;
}

/** The loader that mods run on in an instance: the one that it has, or the one on its way into it. */
function modLoader({ id, version_display }: EnrichedInstance): string | undefined {
  if (version_display.supports_mods) return version_display.loader_key;
  const items = downloadQueue.value.items.map((queued) => queued.install_item);
  if (activeDownload.value) items.push(activeDownload.value.item);
  return items.find(({ content }) => content?.instance_id === id && content.new_game)?.content?.new_game?.loader_key;
}

/** A project, or one version of it, as far as it says where it runs. */
export interface Runnable {
  kind: ContentKind;
  /** The one that Axial chooses first leads. */
  loaders: string[];
  versions?: ContentVersion[];
}

/** The loader that runs a mod in this instance. A plain instance can get any, so there the first one leads. */
function loaderFor(instance: EnrichedInstance, { loaders, versions }: Runnable): string | undefined {
  const own = modLoader(instance);
  const { minecraft_label } = instance.version_display;
  const fitting = versions?.filter((version) => version.game_versions.includes(minecraft_label));
  return loaders.find(
    (loader) =>
      (own ? loader === own : loader in LOADER_LABELS) &&
      (!fitting || fitting.some((version) => version.loaders.includes(loader))),
  );
}

function shaderSupport({ id }: EnrichedInstance): ShaderSupport | undefined {
  return shaders.value?.instanceId === id ? shaders.value.support : undefined;
}

/** Whether this is a shader and no mod exists that could show it in this instance. */
export function isShaderInVain(instance: EnrichedInstance, kind: ContentKind): boolean {
  return kind === 'shader_pack' && shaderSupport(instance)?.state === 'missing';
}

/** The loader that has to come along, because the instance has none yet. */
export function loaderAlong(instance: EnrichedInstance, item: Runnable): string | undefined {
  if (instance.version_display.supports_mods) return undefined;
  if (item.kind === 'mod') return loaderFor(instance, item);
  const support = item.kind === 'shader_pack' ? shaderSupport(instance) : undefined;
  return support?.state === 'needs' ? support.loader_key : undefined;
}

/** The names of everything that has to come along. */
export function comesAlong(instance: EnrichedInstance, kinds: ContentKind[], loader?: string): string {
  const support = kinds.includes('shader_pack') ? shaderSupport(instance) : undefined;
  return [loader && tagLabel(loader), support?.state === 'needs' && support.title].filter(Boolean).join(' and ');
}

export function versionFits(version: ContentVersion, kind: ContentKind, instance: EnrichedInstance | null): boolean {
  if (!instance) return true;
  if (isShaderInVain(instance, kind)) return false;
  const { minecraft_label } = instance.version_display;
  if (minecraft_label !== 'Unknown' && !version.game_versions.includes(minecraft_label)) return false;
  if (!usesLoaderFilter(kind) || version.loaders.length === 0) return true;
  return loaderFor(instance, { kind, loaders: version.loaders }) !== undefined;
}

/** Whether anything of a project can go into the instance. */
export function fits(instance: EnrichedInstance, { kind, loaders, versions }: Runnable): boolean {
  return versions?.length
    ? versions.some((version) => versionFits(version, kind, instance))
    : kind === 'mod'
      ? loaderFor(instance, { kind, loaders }) !== undefined
      : !isShaderInVain(instance, kind);
}

const CHANNEL_RANK: Record<ContentVersion['channel'], number> = { release: 2, beta: 1, alpha: 0 };

/** The version that would be installed here. Only shown: the backend decides, by the same rules. */
export function installCandidate(
  { kind, loaders, versions = [] }: Runnable,
  instance: EnrichedInstance,
): ContentVersion | undefined {
  const along = kind === 'mod' ? loaderAlong(instance, { kind, loaders, versions }) : undefined;
  const installable = (version: ContentVersion): boolean => {
    const primaries = version.files.filter((file) => file.primary).length;
    return primaries === 1 || (primaries === 0 && version.files.length === 1);
  };
  return versions
    .filter(
      (version) =>
        installable(version) && versionFits(version, kind, instance) && (!along || version.loaders.includes(along)),
    )
    .reduce<ContentVersion | undefined>((best, version) => {
      if (!best) return version;
      const rank = CHANNEL_RANK[version.channel] - CHANNEL_RANK[best.channel];
      if (rank !== 0) return rank > 0 ? version : best;
      return (version.published ?? '') > (best.published ?? '') ? version : best;
    }, undefined);
}
