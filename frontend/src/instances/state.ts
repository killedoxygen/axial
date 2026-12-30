import { batch, computed, effect, signal } from '@preact/signals';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { LibraryView } from '../generated/LibraryView';

export const instances = signal<EnrichedInstance[]>([]);
/** What the install queue had completed when the instances were last checked. */
export const checkedInstalls = signal<number | null>(null);
/** The colours of the next instances, the best one first. */
export const tones = signal<number[]>([]);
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
    checkedInstalls.value = library.registry_revision;
    tones.value = library.tones;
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
