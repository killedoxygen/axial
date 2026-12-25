import { batch, computed, effect, signal } from '@preact/signals';
import type { DeletionSnapshot } from '../generated/DeletionSnapshot';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { LibraryView } from '../generated/LibraryView';

export const instances = signal<EnrichedInstance[]>([]);
/** Removals that still have to finish or to be undone. */
export const unfinishedRemovals = signal<DeletionSnapshot[]>([]);
/** What the install queue had completed when the instances were last checked. */
export const checkedInstalls = signal<number | null>(null);
export const selectedInstanceId = signal<string | null>(null);

export const selectedInstance = computed<EnrichedInstance | null>(() => {
  const id = selectedInstanceId.value;
  if (!id) return null;
  return instances.value.find((i) => i.id === id) ?? null;
});

export function selectInstance(id: string | null): void {
  selectedInstanceId.value = id;
}

export function receiveLibrary(library: LibraryView): void {
  const ours = new Map(instances.value.map((instance) => [instance.id, instance]));
  batch(() => {
    // An edit from here may be newer than what the library was read with.
    instances.value = library.instances.map((instance) => {
      const known = ours.get(instance.id);
      return known && known.revision > instance.revision ? known : instance;
    });
    unfinishedRemovals.value = library.deletions;
    checkedInstalls.value = library.registry_revision;
  });
}

/** Resolves once the library is as a command promised. */
export function libraryShows(expected: (instances: EnrichedInstance[]) => boolean): Promise<void> {
  return new Promise((resolve) => {
    const stop = effect(() => {
      if (!expected(instances.value)) return;
      resolve();
      queueMicrotask(() => stop());
    });
  });
}

export function updateInstanceInList(updated: EnrichedInstance): void {
  instances.value = instances.value.map((i) => (i.id === updated.id && updated.revision >= i.revision ? updated : i));
}
