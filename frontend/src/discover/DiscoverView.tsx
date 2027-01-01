import type { JSX } from 'preact';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Button, Empty, IconButton, Input, Kbd, KeyLegend, Ring, Tabs } from '../ui/Atoms';
import { InstanceFacts } from '../ui/InstanceState';
import { Page, PageTop, Toolbar } from '../ui/Page';
import { holdPlaces } from '../ui/motion';
import { Pill, Pills } from '../ui/Pills';
import { SelectField } from '../ui/Select';
import { searchContent, type ContentSearchInput } from '../content/api';
import { cachedView, listViews } from '../create/catalog';
import { instances } from '../instances/state';
import type { ContentKind } from '../generated/ContentKind';
import { navigate } from '../app/route';
import { errMessage } from '../app/toast';
import { actionVerb } from './ContentAction';
import { gameVersionOptions, KIND_CATEGORIES, LOADER_OPTIONS, SORT_OPTIONS } from './filters';
import { staging } from './fit';
import { isShaderInVain } from './in-instance';
import { InstallConflictSheet, useInstallFlow } from './install-flow';
import { InstallTarget } from './InstallTarget';
import { ResultGhost, ResultRow } from './ResultRow';
import {
  gameLabel,
  InstanceTargetPicker,
  KIND_NOUN,
  KIND_TABS,
  NO_SHADERS,
  tagLabel,
  usesLoaderFilter,
} from './shared';
import {
  category,
  clearFilters,
  fitOnly,
  gameVersion,
  kind,
  listed,
  loader,
  loading,
  loadingMore,
  query,
  requestDiscoverSearch,
  requestMoreDiscoverResults,
  resultInHand,
  results,
  searchError,
  sort,
  targetInstance,
  total,
  tray,
  showKind,
} from './state';
import { Picks } from './Picks';
import { inHandResult, useResultKeys } from './use-result-keys';

const PAGE_SIZE = 40;
const SEARCH_DEBOUNCE_MS = 220;
const QUICK_CATEGORIES = 4;
/** Where looks are what is being chosen, a result shows its screenshot. Four in ten modpacks have none, all have art. */
const COVER_KINDS: ReadonlySet<ContentKind> = new Set(['resource_pack', 'shader_pack']);

function commonCategories(): string[] {
  const count = (slug: string): number => listed.value.filter((item) => item.categories.includes(slug)).length;
  return KIND_CATEGORIES[kind.value]
    .map((slug) => ({ slug, count: count(slug) }))
    .filter((one) => one.count > 0)
    .sort((a, b) => b.count - a.count)
    .slice(0, QUICK_CATEGORIES)
    .map((one) => one.slug);
}

export function DiscoverView(): JSX.Element {
  const instance = targetInstance.value;
  const flow = useInstallFlow(instance?.id);
  const [attempt, setAttempt] = useState(0);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const currentKind = kind.value;
  const currentCategory = category.value;
  const trimmedQuery = query.value.trim();
  // A pack brings its own loader and version, so the picks never narrow the packs themselves.
  const staged = staging.value;
  const fit = instance || currentKind === 'modpack' ? null : staged.fit;
  const fitting = fit !== null && (fitOnly.value ?? staged.packs.length > 0);
  const activeVersion = instance
    ? instance.version_display.minecraft_label
    : fitting
      ? fit.gameVersion
      : gameVersion.value;
  // Any loader can still come into an instance without one. When it does, the open list stays as it is, and the next
  // search narrows to it.
  const asked = JSON.stringify([instance?.id, currentKind, activeVersion, currentCategory, trimmedQuery, sort.value]);
  const runsOn = instance ? instance.version_display.loader_key : fitting ? fit.loader : loader.value;
  const narrowed = useRef({ asked: '', loader: '' });
  if (!instance || narrowed.current.asked !== asked) {
    narrowed.current = { asked, loader: usesLoaderFilter(currentKind) && runsOn !== 'vanilla' ? runsOn : '' };
  }
  const activeLoader = narrowed.current.loader;

  const browseVersions = !instance && !fitting;
  useEffect(() => {
    if (browseVersions) listViews(['vanilla']);
  }, [browseVersions]);
  const catalog = cachedView('vanilla');
  const versionOptions = useMemo(
    () => gameVersionOptions(instances.value, catalog?.versions ?? []),
    [instances.value, catalog],
  );

  const searchInput: ContentSearchInput = {
    kind: currentKind,
    query: trimmedQuery || undefined,
    loader: activeLoader || undefined,
    gameVersion: activeVersion || undefined,
    category: currentCategory || undefined,
    sort: sort.value,
    limit: PAGE_SIZE,
    instanceId: instance?.id,
  };
  const context = [currentKind, activeLoader, activeVersion, currentCategory, instance?.id ?? ''];
  const searchKey = JSON.stringify([...context, trimmedQuery, sort.value]);
  const previous = useRef<{ query: string; attempt: number } | null>(null);

  useEffect(() => {
    const before = previous.current;
    previous.current = { query: trimmedQuery, attempt };
    requestDiscoverSearch({
      key: searchKey,
      contextKey: JSON.stringify(context),
      input: searchInput,
      search: searchContent,
      errorMessage: errMessage,
      debounceMs: before && before.query !== trimmedQuery ? SEARCH_DEBOUNCE_MS : 0,
      force: before !== null && before.attempt !== attempt,
    });
  }, [searchKey, attempt]);

  useEffect(() => {
    searchRef.current?.focus({ preventScroll: true });
  }, []);

  const open = (canonicalId: string): void => navigate({ name: 'content', id: canonicalId, target: instance?.id });
  useResultKeys({ listRef, searchRef, searchKey, onOpen: open });

  const changeKind = (next: ContentKind): void => {
    showKind(next);
    if (!usesLoaderFilter(next)) loader.value = '';
  };

  const noShaders = instance && isShaderInVain(instance, currentKind);
  const items = noShaders ? [] : listed.value;
  const found = noShaders ? 0 : total.value - (results.value.length - items.length);
  const isLoading = loading.value;
  const error = searchError.value;
  const inHand = inHandResult();
  const kindLabel = KIND_TABS.find((tab) => tab.id === currentKind)!.label.toLowerCase();
  const fitsLabel = instance
    ? ` for ${gameLabel(instance)}`
    : fitting
      ? ` for ${fit.loaderLabel} ${fit.gameVersion}`
      : '';
  const covers = COVER_KINDS.has(currentKind);

  // The quick refinements stay put while one of them is narrowing the results they were drawn from.
  const quick = useRef<{ kind: ContentKind; slugs: string[] }>({ kind: currentKind, slugs: [] });
  if (!currentCategory || quick.current.kind !== currentKind) {
    quick.current = { kind: currentKind, slugs: commonCategories() };
  }

  const settle = useRef<(() => void) | null>(null);
  useLayoutEffect(() => {
    settle.current?.();
    settle.current = null;
  }, [filtersOpen]);

  const held = items.find((item) => item.canonical_id === inHand);
  const verb = held ? actionVerb(held, instance) : null;

  return (
    <Page>
      <PageTop
        tools={
          instance ? (
            <InstallTarget instance={instance} />
          ) : (
            // The picks ask the same in their own bar, and a modpack becomes an instance of its own.
            tray.value.length === 0 &&
            currentKind !== 'modpack' && (
              <InstanceTargetPicker onPick={(id) => navigate({ name: 'discover', target: id })} />
            )
          )
        }
      >
        <Tabs tabs={KIND_TABS} active={currentKind} onSelect={changeKind} label="Content type" lead />
      </PageTop>

      <Input
        lead
        inputRef={searchRef}
        value={query.value}
        onChange={(value) => {
          // A new search starts with what fits it best.
          if (!query.value.trim() && value.trim()) sort.value = 'relevance';
          query.value = value;
        }}
        icon="search"
        placeholder={`Search ${kindLabel}`}
        ariaLabel={`Search ${kindLabel}`}
        trailing={
          <>
            {isLoading ? (
              <Ring size={14} />
            ) : (
              !error &&
              found > 0 && (
                <span class="cp-discover-count" aria-live="polite">
                  {found.toLocaleString()} {found === 1 ? KIND_NOUN[currentKind] : kindLabel}
                </span>
              )
            )}
            {query.value ? (
              <IconButton
                icon="x"
                tooltip="Clear search"
                onClick={() => {
                  query.value = '';
                  searchRef.current?.focus();
                }}
              />
            ) : (
              <Kbd>/</Kbd>
            )}
          </>
        }
      />

      <Toolbar
        filters
        tools={
          <SelectField
            value={sort.value}
            onChange={(value) => {
              sort.value = value;
            }}
            options={SORT_OPTIONS}
            ariaLabel="Sort by"
          />
        }
      >
        {instance ? (
          <InstanceFacts inst={instance} />
        ) : (
          <>
            {fit && (
              <Pill
                on={fitting}
                icon="check"
                title={
                  fitting
                    ? 'Showing only what runs with your picks. Press to browse everything.'
                    : `Show only what runs on ${fit.loaderLabel} ${fit.gameVersion}, like your picks`
                }
                onClick={() => {
                  fitOnly.value = !fitting;
                }}
              >
                Fits your picks
              </Pill>
            )}
            {!fitting && usesLoaderFilter(currentKind) && (
              <SelectField
                value={loader.value}
                onChange={(value) => {
                  loader.value = value;
                }}
                options={LOADER_OPTIONS}
                ariaLabel="Loader"
              />
            )}
            {!fitting && (
              <SelectField
                value={gameVersion.value}
                onChange={(value) => {
                  gameVersion.value = value;
                }}
                options={versionOptions}
                ariaLabel="Minecraft version"
              />
            )}
          </>
        )}
        <Pill
          on={filtersOpen}
          icon="sliders"
          opens
          onClick={() => {
            const page = searchRef.current!.closest('.cp-page')!;
            settle.current = holdPlaces([
              ...page.querySelectorAll<HTMLElement>('.cp-toolbar .cp-pill, .cp-toolbar ~ *'),
            ]);
            setFiltersOpen(!filtersOpen);
          }}
        >
          Categories
        </Pill>
        <Pills
          label="Categories"
          value={currentCategory}
          options={KIND_CATEGORIES[currentKind].map((slug) => ({ value: slug, label: tagLabel(slug) }))}
          few={filtersOpen ? undefined : [currentCategory, ...quick.current.slugs]}
          onChange={(value) => {
            category.value = value;
          }}
        />
      </Toolbar>

      {error ? (
        <Empty
          tone="err"
          title="Search did not load"
          actions={
            <Button variant="secondary" icon="refresh" onClick={() => setAttempt((value) => value + 1)}>
              Try again
            </Button>
          }
        >
          {error}
        </Empty>
      ) : isLoading && items.length === 0 ? (
        <div class="cp-table cp-table--lg cp-discover-list" data-covers={covers} data-kind={currentKind}>
          {Array.from({ length: 6 }, (_, index) => (
            <ResultGhost key={index} covers={covers} />
          ))}
        </div>
      ) : noShaders ? (
        <Empty title={`No shaders for ${gameLabel(instance)}`}>{NO_SHADERS}</Empty>
      ) : items.length === 0 ? (
        <Empty
          title="Nothing matched"
          actions={
            (trimmedQuery || activeLoader || activeVersion || currentCategory) && (
              <Button
                variant="secondary"
                onClick={() => {
                  clearFilters();
                  fitOnly.value = false;
                }}
              >
                Clear filters
              </Button>
            )
          }
        >
          {trimmedQuery
            ? `No ${kindLabel} named “${trimmedQuery}”${fitsLabel}.`
            : `No ${kindLabel}${fitsLabel} to show here.`}
        </Empty>
      ) : (
        <>
          <div
            class="cp-table cp-table--lg cp-discover-list"
            role="list"
            ref={listRef}
            data-loading={isLoading}
            data-covers={covers}
            data-kind={currentKind}
          >
            {items.map((item) => (
              <ResultRow
                key={item.canonical_id}
                item={item}
                browsing={currentKind}
                covers={covers}
                instance={instance}
                flow={flow}
                inHand={item.canonical_id === inHand}
                onHold={() => {
                  resultInHand.value = item.canonical_id;
                }}
                onOpen={() => open(item.canonical_id)}
              />
            ))}
          </div>
          {results.value.length < total.value && (
            <Button
              variant="secondary"
              busy={loadingMore.value}
              disabled={isLoading || loadingMore.value}
              onClick={() =>
                requestMoreDiscoverResults({
                  key: searchKey,
                  input: { ...searchInput, offset: results.value.length },
                  search: searchContent,
                })
              }
            >
              Load more
            </Button>
          )}
          <KeyLegend
            keys={[
              [['ArrowUp', 'ArrowDown'], 'move'],
              ...(verb ? ([[['Enter'], verb]] as const) : []),
              [['ArrowRight'], 'details'],
              [['/'], 'search'],
            ]}
          />
        </>
      )}

      <InstallConflictSheet flow={flow} />
      <Picks />
    </Page>
  );
}
