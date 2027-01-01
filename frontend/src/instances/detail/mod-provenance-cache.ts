import { signal } from '@preact/signals';
import type { AvailableUpdate } from '../../generated/AvailableUpdate';
import type { InstalledEntry } from '../../generated/InstalledEntry';
import type { InstalledPack } from '../../generated/InstalledPack';

export interface ModProvenance {
  /** By filename. */
  entries: Map<string, InstalledEntry>;
  /** Of every kind, for the resource and shader packs. */
  managed: InstalledEntry[];
  packs: InstalledPack[];
  /** Of every kind, by canonical id. */
  updates: Map<string, AvailableUpdate>;
  updateError?: string;
  /** What the updates were last asked about, and when. Not there until every project has answered. */
  checked?: { about: string; at: number };
  /** The provider's picture of each managed project, by canonical id; null where it has none. */
  art: Map<string, string | null>;
}

// A signal, so that the header follows what a pane has read.
const provenanceCache = signal<ReadonlyMap<string, ModProvenance>>(new Map());
const provenanceGenerations = new Map<string, number>();
let nextGeneration = 0;

export function cachedModProvenance(instanceId: string): ModProvenance | null {
  return provenanceCache.value.get(instanceId) ?? null;
}

export function beginModProvenanceRefresh(instanceId: string): number {
  const generation = ++nextGeneration;
  provenanceGenerations.set(instanceId, generation);
  return generation;
}

export function isCurrentModProvenanceRefresh(instanceId: string, generation: number): boolean {
  return provenanceGenerations.get(instanceId) === generation;
}

export function cacheModProvenance(instanceId: string, provenance: ModProvenance): void {
  provenanceCache.value = new Map(provenanceCache.value).set(instanceId, provenance);
}

/** The next look asks the provider for updates, whatever it said before. */
export function forgetUpdateCheck(instanceId: string): void {
  const last = cachedModProvenance(instanceId);
  if (last) cacheModProvenance(instanceId, { ...last, checked: undefined });
}
