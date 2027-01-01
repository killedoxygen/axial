import { onGameplayIdle } from '../ui/use-now';
import { getContentDetail } from '../content/api';
import type { ContentDetail } from '../generated/ContentDetail';

const DETAIL_CACHE_MAX = 32;
const DETAIL_FRESH_FOR_MS = 2 * 60 * 1000;
const DETAIL_MAX_AGE_MS = 15 * 60 * 1000;
/** How many details are asked for at once before one that nobody opened yet has to wait for that. */
const PREFETCH_LIMIT = 3;

interface CacheEntry<T> {
  value: T;
  loadedAt: number;
}

export interface DetailCacheOptions {
  maxEntries?: number;
  freshForMs?: number;
  maxAgeMs?: number;
  now?: () => number;
}

export interface DetailCache<T> {
  setIdle: (idle: boolean) => void;
  cached: (key: string) => T | undefined;
  load: (key: string) => Promise<T>;
  schedulePrefetch: (key: string, delayMs?: number) => () => void;
}

/** Keeps the last details. Requests for the same key share one fetch. */
export function createDetailCache<T>(
  fetchDetail: (key: string) => Promise<T>,
  options: DetailCacheOptions = {},
): DetailCache<T> {
  const maxEntries = options.maxEntries ?? DETAIL_CACHE_MAX;
  const freshForMs = options.freshForMs ?? DETAIL_FRESH_FOR_MS;
  const maxAgeMs = options.maxAgeMs ?? DETAIL_MAX_AGE_MS;
  const now = options.now ?? Date.now;

  const entries = new Map<string, CacheEntry<T>>();
  const inflight = new Map<string, Promise<T>>();
  let idle = false;
  const setIdle = (next: boolean): void => {
    idle = next;
    if (idle) entries.clear();
  };

  const entry = (key: string, touch: boolean): CacheEntry<T> | undefined => {
    const hit = entries.get(key);
    if (!hit) return undefined;
    if (now() - hit.loadedAt >= maxAgeMs) {
      entries.delete(key);
      return undefined;
    }
    if (touch) {
      entries.delete(key);
      entries.set(key, hit);
    }
    return hit;
  };

  const isFresh = (key: string): boolean => {
    const hit = entry(key, false);
    return hit !== undefined && now() - hit.loadedAt < freshForMs;
  };

  const store = (key: string, value: T): void => {
    entries.delete(key);
    entries.set(key, { value, loadedAt: now() });
    while (entries.size > maxEntries) {
      const oldest = entries.keys().next().value;
      if (oldest === undefined) break;
      entries.delete(oldest);
    }
  };

  const cached = (key: string): T | undefined => entry(key, true)?.value;

  const load = (key: string): Promise<T> => {
    if (!key) return Promise.reject(new Error('A content detail key is required'));

    const hit = entry(key, true);
    if (hit && now() - hit.loadedAt < freshForMs) return Promise.resolve(hit.value);

    const pending = inflight.get(key);
    if (pending) return pending;

    const request = fetchDetail(key)
      .then((value) => {
        if (!idle) store(key, value);
        return value;
      })
      .finally(() => inflight.delete(key));
    inflight.set(key, request);
    return request;
  };

  const schedulePrefetch = (key: string, delayMs = 0): (() => void) => {
    if (idle || !key || isFresh(key)) return () => {};

    const timer = setTimeout(() => {
      if (!idle && inflight.size < PREFETCH_LIMIT) void load(key).catch(() => {});
    }, delayMs);
    return () => clearTimeout(timer);
  };

  return { cached, load, schedulePrefetch, setIdle };
}

const contentDetailCache = createDetailCache(getContentDetail);
onGameplayIdle(contentDetailCache.setIdle);

export function cachedDetail(canonicalId: string): ContentDetail | undefined {
  return contentDetailCache.cached(canonicalId);
}

export function loadDetail(canonicalId: string): Promise<ContentDetail> {
  return contentDetailCache.load(canonicalId);
}

export function scheduleDetailPrefetch(canonicalId: string, delayMs = 0): () => void {
  return contentDetailCache.schedulePrefetch(canonicalId, delayMs);
}
