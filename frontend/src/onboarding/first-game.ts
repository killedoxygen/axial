import { effect, signal } from '@preact/signals';
import { navigate } from '../app/route';
import { contentCompatibility, planInstanceSetup } from '../content/api';
import { cachedView, fetchView, listViews } from '../create/catalog';
import { loaderBuilds } from '../create/api';
import { createInstance, type CreateInstanceArgs } from '../create/create-instance';
import { defaultIconFor, defaultNameFor, loaderKeyFromWire, type LoaderKey } from '../create/defaults';
import { sourceIdFromLoaderKey, versionRow, type VersionRowModel } from '../create/versions';
import { kind, loading } from '../discover/state';
import { importLaunchers } from '../import/api';
import type { ContentKind } from '../generated/ContentKind';
import type { ImportLauncher } from '../generated/ImportLauncher';
import type { ModpackTarget } from '../generated/ModpackTarget';
import type { ResolutionSelection } from '../generated/ResolutionSelection';

export const LOADERS = ['fabric', 'neoforge', 'forge', 'quilt'] as const;

export interface FirstGame {
  pick: 'before' | 'plain' | 'shaders' | 'mods' | 'pack' | 'old';
  /** The launchers with something to bring over. Settled before the pictures show, so none is added later. */
  before: ImportLauncher[];
  loader: (typeof LOADERS)[number];
  /** The Minecraft version asked for under each picture. One that wasn't asked keeps its own default. */
  asked: Partial<Record<FirstGame['pick'], string>>;
}

let launchers: ImportLauncher[] = [];

/** Looked for a step early. Finding none, or not being able to look, only leaves that picture out. */
export function findLaunchers(): void {
  void importLaunchers()
    .then((found) => (launchers = found.filter(({ problem }) => !problem)))
    .catch(() => undefined);
}

/** The choice that is open at first: what the player already has, or plain Minecraft. */
export const firstGame = (): FirstGame => ({
  pick: launchers.length ? 'before' : 'plain',
  before: launchers,
  loader: 'fabric',
  asked: {},
});

/** Iris and Complementary Unbound. A new instance with both starts with the pack already on. */
const SHADERS: ResolutionSelection[] = [
  { canonical_id: 'modrinth:YL57xq9U', kind: 'mod' },
  { canonical_id: 'modrinth:R6NEzAwj', kind: 'shader_pack' },
];
const shaderVersions = signal<ReadonlySet<string>>(new Set());

async function listShaderVersions(): Promise<void> {
  const { candidates } = await contentCompatibility(SHADERS);
  shaderVersions.value = new Set(
    candidates.filter(({ loader, complete }) => loader === 'fabric' && complete).map((fit) => fit.game_version),
  );
}

/** Fetched a step early, so every choice already knows its versions, and again if that failed. */
export function listVersions(): void {
  listViews(['vanilla', ...LOADERS.map(sourceIdFromLoaderKey)]);
  if (!shaderVersions.value.size) void listShaderVersions().catch(() => undefined);
}

const loaderFor = ({ pick, loader }: FirstGame): LoaderKey =>
  pick === 'mods' ? loader : pick === 'shaders' ? 'fabric' : 'vanilla';

/** The versions a choice can start on, newest first. A pack brings its own, and snapshots wait in the launcher. */
export function versionsFor(game: FirstGame): VersionRowModel[] {
  if (game.pick === 'pack' || game.pick === 'before') return [];
  const source = sourceIdFromLoaderKey(loaderFor(game));
  return (cachedView(source)?.versions ?? [])
    .filter((row) => row.source_id === source && row.create_enabled)
    .map(versionRow)
    .filter(
      ({ id, channel }) =>
        (channel === 'release' || channel === 'legacy') && (game.pick !== 'shaders' || shaderVersions.value.has(id)),
    );
}

/** The version asked for. Until one is, an older version is the one most still play and the rest are the newest. */
export const versionFor = (
  { pick, asked }: FirstGame,
  versions: readonly VersionRowModel[],
): VersionRowModel | undefined =>
  versions.find(({ id }) => id === (asked[pick] ?? (pick === 'old' ? '1.8.9' : null))) ?? versions[0];

/** A Minecraft version isn't creatable with a loader until one of the loader's builds is chosen for it. */
async function withLoader(loader: LoaderKey, version: string): Promise<string> {
  const { auto } = await loaderBuilds(sourceIdFromLoaderKey(loader), version);
  if (!auto.enabled) throw new Error(auto.disabled_reason ?? 'Could not choose a loader build. Try again.');
  return auto.selection_id;
}

async function create(
  loader: LoaderKey,
  args: Pick<CreateInstanceArgs, 'name' | 'selectionId' | 'setupPlanId' | 'modpack'>,
): Promise<string> {
  const result = await createInstance({ ...args, icon: defaultIconFor(loader) });
  if (!result.ok) throw new Error(result.error);
  return result.id;
}

async function installWithShaders(version: string): Promise<void> {
  const { plan_id, selection_id, plan } = await planInstanceSetup(
    await withLoader('fabric', version),
    { kind: 'draft', loader: 'fabric', game_version: version },
    SHADERS,
  );
  if (!plan_id) throw new Error(plan.conflicts[0]?.detail ?? 'Could not prepare the shaders. Try again.');
  await create('fabric', { name: 'Minecraft with shaders', selectionId: selection_id, setupPlanId: plan_id });
}

export async function installPack(pack: ModpackTarget): Promise<void> {
  await create(loaderKeyFromWire(pack.loader), {
    name: pack.name,
    selectionId: pack.selection_id,
    modpack: { canonicalId: pack.canonical_id, versionId: pack.version_id },
  });
}

/** Results that take longer than this aren't waited for. They come into the open window. */
const PATIENCE = 1200;

/** Discover, with its first results drawn: the window opens on a page that is already still. */
async function browse(what: ContentKind, target?: string): Promise<void> {
  kind.value = what;
  navigate({ name: 'discover', target });
  await new Promise<void>((resolve) => {
    window.setTimeout(resolve, PATIENCE);
    let asked = false;
    const stop = effect(() => {
      if (loading.value) asked = true;
      else if (asked) requestAnimationFrame(() => window.setTimeout(() => (stop(), resolve())));
    });
  });
}

/** Does what the open picture said, and leaves the window where that choice continues. */
export async function startFirstGame(game: FirstGame): Promise<void> {
  if (game.pick === 'before') return navigate({ name: 'import' });
  if (game.pick === 'pack') return browse('modpack');
  const loader = loaderFor(game);
  if (!versionsFor(game).length) {
    await fetchView(sourceIdFromLoaderKey(loader));
    if (game.pick === 'shaders') await listShaderVersions();
  }
  const version = versionFor(game, versionsFor(game));
  if (!version) throw new Error('Could not load Minecraft versions. Check your connection and try again.');
  if (game.pick === 'shaders') return installWithShaders(version.id);
  const name = defaultNameFor(loader, version.displayName);
  if (loader === 'vanilla') {
    await create(loader, { name: `Minecraft ${name}`, selectionId: version.selectionId });
    return;
  }
  await browse('mod', await create(loader, { name, selectionId: await withLoader(loader, version.id) }));
}
