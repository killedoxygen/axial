import { computed, effect, signal } from '@preact/signals';
import { contentRevision } from '../content/activity';
import { listInstanceContent } from '../content/api';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { InstallItem } from '../generated/InstallItem';
import type { InstallState } from '../generated/InstallState';
import { activeDownload, downloadQueue } from '../install/queue';
import { targetInstance } from './state';

/** The version of each project the target instance has, read again whenever content changes. */
const held = signal<{ instanceId: string; versions: ReadonlyMap<string, string> } | null>(null);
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
