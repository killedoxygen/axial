import { computed, effect, signal } from '@preact/signals';
import { instances } from '../instances/state';
import { route } from '../app/route';
import type { ContentKind } from '../generated/ContentKind';
import type { ResolutionSelection } from '../generated/ResolutionSelection';
import type { ContentSort } from '../content/api';
import type { SearchItem } from '../generated/SearchItem';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { createDiscoverSearchLifecycle, type DiscoverLoadMoreRequest, type DiscoverSearchRequest } from './search';

export const query = signal('');
export const kind = signal<ContentKind>('mod');
export const loader = signal('');
export const gameVersion = signal('');
export const category = signal('');
export const sort = signal<ContentSort>('relevance');
// An order belongs to one visit; the next one starts with what fits best.
effect(() => {
  if (route.value.name !== 'discover' && route.value.name !== 'content') sort.value = 'relevance';
});
/** Shows another kind. Each has its own categories. */
export function showKind(next: ContentKind): void {
  if (kind.value === next) return;
  kind.value = next;
  category.value = '';
}

/**
 * Whether browsing is narrowed to what the picks run on. Unset, it follows them: a staged pack fixes its loader
 * and version, so it narrows; picks alone can still land on several versions, so they do not.
 */
export const fitOnly = signal<boolean | null>(null);

export const results = signal<SearchItem[]>([]);
const isOverview = signal(true);
/**
 * The results on the page. A mod that is only a library comes along with the mods that need it, so nobody picks it
 * from the overview; a search or its category still lists it.
 */
export const listed = computed<SearchItem[]>(() =>
  isOverview.value
    ? results.value.filter(({ categories }) => categories.length !== 1 || categories[0] !== 'library')
    : results.value,
);
/** The result the pointer or the arrow keys last took; kept across a visit to its details. */
export const resultInHand = signal<string | null>(null);
export const total = signal(0);
/**
 * The search that the current results belong to, so that coming back doesn't fetch them again.
 */
export const loadedSearchKey = signal('');
const loadedContextKey = signal('');
const loadedAt = signal<number | null>(null);
export const loading = signal(false);
export const loadingMore = signal(false);
export const searchError = signal<string | null>(null);

const discoverSearchLifecycle = createDiscoverSearchLifecycle({
  read: () => ({
    loadedSearchKey: loadedSearchKey.value,
    loadedContextKey: loadedContextKey.value,
    loadedAt: loadedAt.value,
    results: results.value,
    isOverview: isOverview.value,
    total: total.value,
    loading: loading.value,
    loadingMore: loadingMore.value,
    searchError: searchError.value,
  }),
  update: (patch) => {
    if (patch.loadedSearchKey !== undefined) loadedSearchKey.value = patch.loadedSearchKey;
    if (patch.loadedContextKey !== undefined) loadedContextKey.value = patch.loadedContextKey;
    if (patch.loadedAt !== undefined) loadedAt.value = patch.loadedAt;
    if (patch.results !== undefined) results.value = patch.results;
    if (patch.isOverview !== undefined) isOverview.value = patch.isOverview;
    if (patch.total !== undefined) total.value = patch.total;
    if (patch.loading !== undefined) loading.value = patch.loading;
    if (patch.loadingMore !== undefined) loadingMore.value = patch.loadingMore;
    if (patch.searchError !== undefined) searchError.value = patch.searchError;
  },
});

export function requestDiscoverSearch(request: DiscoverSearchRequest): void {
  discoverSearchLifecycle.search(request);
}

export function requestMoreDiscoverResults(request: DiscoverLoadMoreRequest): void {
  discoverSearchLifecycle.loadMore(request);
}

export function clearFilters(): void {
  query.value = '';
  loader.value = '';
  gameVersion.value = '';
  category.value = '';
}

export interface TrayItem {
  canonical_id: string;
  kind: ContentKind;
  title: string;
  icon_url?: string;
  version_id?: string;
  version_label?: string;
}

export const tray = signal<TrayItem[]>([]);

export const targetInstance = computed<EnrichedInstance | null>(() => {
  const r = route.value;
  const id = r.name === 'discover' || r.name === 'content' ? r.target : undefined;
  if (!id) return null;
  return instances.value.find((instance) => instance.id === id) ?? null;
});

export const contentTargets = computed<EnrichedInstance[]>(() =>
  instances.value.filter((instance) => instance.version_display.minecraft_label !== 'Unknown'),
);

export function isStaged(canonicalId: string): boolean {
  return tray.value.some((item) => item.canonical_id === canonicalId);
}

export function stagedItem(canonicalId: string): TrayItem | undefined {
  return tray.value.find((item) => item.canonical_id === canonicalId);
}

export function stage(item: TrayItem): void {
  const rest = tray.value.filter((existing) => existing.canonical_id !== item.canonical_id);
  tray.value = [...rest, item];
}

export function stageContent(
  item: { canonical_id: string; kind: ContentKind; title: string; icon_url?: string },
  version?: { id: string; version_number: string },
): void {
  stage({
    canonical_id: item.canonical_id,
    kind: item.kind,
    title: item.title,
    icon_url: item.icon_url,
    ...(version ? { version_id: version.id, version_label: version.version_number } : {}),
  });
}

export function unstage(canonicalId: string): void {
  tray.value = tray.value.filter((item) => item.canonical_id !== canonicalId);
}

export function clearTray(): void {
  tray.value = [];
}

/** Drop the picks an accepted install took. One staged or switched to another version since was not in it and stays. */
export function unstageAll(taken: readonly ResolutionSelection[]): void {
  const versions = new Map(taken.map((selection) => [selection.canonical_id, selection.version_id]));
  tray.value = tray.value.filter(
    (item) => !versions.has(item.canonical_id) || versions.get(item.canonical_id) !== item.version_id,
  );
}

export function selectionOf(item: Pick<TrayItem, 'canonical_id' | 'kind' | 'version_id'>): ResolutionSelection {
  return {
    canonical_id: item.canonical_id,
    kind: item.kind,
    ...(item.version_id ? { version_id: item.version_id } : {}),
  };
}
