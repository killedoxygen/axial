import { computed, effect, signal } from '@preact/signals';
import { instances } from '../instances/state';
import { route } from '../app/route';
import type { ContentKind } from '../generated/ContentKind';
import type { ResolutionSelection } from '../generated/ResolutionSelection';
import type { ContentSort } from '../content/api';
import type { SearchItem } from '../generated/SearchItem';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import {
  createDiscoverSearchLifecycle,
  type DiscoverLoadMoreRequest,
  type DiscoverSearchRequest,
  type DiscoverSearchSnapshot,
} from './search';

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
/**
 * Whether browsing is narrowed to what the picks run on. Unset, it follows them: a staged pack fixes its loader
 * and version, so it narrows; picks alone can still land on several versions, so they do not.
 */
export const fitOnly = signal<boolean | null>(null);

const search = signal<DiscoverSearchSnapshot>({
  loadedSearchKey: '',
  loadedContextKey: '',
  loadedAt: null,
  results: [],
  isOverview: true,
  total: 0,
  loading: false,
  loadingMore: false,
  searchError: null,
});
export const results = computed(() => search.value.results);
/**
 * The results on the page. A mod that is only a library comes along with the mods that need it, so nobody picks it
 * from the overview; a search or its category still lists it.
 */
export const listed = computed<SearchItem[]>(() =>
  search.value.isOverview
    ? results.value.filter(({ categories }) => categories.length !== 1 || categories[0] !== 'library')
    : results.value,
);
/** The result the pointer or the arrow keys last took; kept across a visit to its details. */
export const resultInHand = signal<string | null>(null);
export const total = computed(() => search.value.total);
/**
 * The search that the current results belong to, so that coming back doesn't fetch them again.
 */
export const loadedSearchKey = computed(() => search.value.loadedSearchKey);
export const loading = computed(() => search.value.loading);
export const loadingMore = computed(() => search.value.loadingMore);
export const searchError = computed(() => search.value.searchError);

const discoverSearchLifecycle = createDiscoverSearchLifecycle({
  read: () => search.value,
  update: (patch) => {
    search.value = { ...search.value, ...patch };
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

export function stagedItem(canonicalId: string): TrayItem | undefined {
  return tray.value.find((item) => item.canonical_id === canonicalId);
}

export function stageContent(
  item: { canonical_id: string; kind: ContentKind; title: string; icon_url?: string },
  version?: { id: string; version_number: string },
): void {
  const picked: TrayItem = {
    canonical_id: item.canonical_id,
    kind: item.kind,
    title: item.title,
    icon_url: item.icon_url,
    ...(version ? { version_id: version.id, version_label: version.version_number } : {}),
  };
  tray.value = [...tray.value.filter((existing) => existing.canonical_id !== item.canonical_id), picked];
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
