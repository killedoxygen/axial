import { signal } from '@preact/signals';
import { createView } from './api';
import type { CreateView } from '../generated/CreateView';
import type { CreateSourceId } from './versions';

const views = new Map<CreateSourceId, CreateView>();
const listing = new Map<CreateSourceId, Promise<CreateView>>();
const revision = signal(0);

export function cachedView(source: CreateSourceId): CreateView | null {
  revision.value;
  return views.get(source) ?? null;
}

/** Search, the create card and version filters share one in-flight listing per source. */
export function fetchView(source: CreateSourceId): Promise<CreateView> {
  const pending = listing.get(source);
  if (pending) return pending;
  const request = createView(source)
    .then((view) => {
      views.set(source, view);
      return view;
    })
    .finally(() => {
      listing.delete(source);
      revision.value++;
    });
  listing.set(source, request);
  revision.value++;
  return request;
}

export function listViews(sources: readonly CreateSourceId[]): void {
  for (const source of sources) {
    const view = views.get(source);
    if (!view?.versions.length || view.notices.length) void fetchView(source).catch(() => undefined);
  }
}

export function viewsPending(sources: readonly CreateSourceId[]): boolean {
  revision.value;
  return sources.some((source) => listing.has(source));
}
