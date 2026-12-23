import { navigate, openCreate } from '../app/route';
import { contentCompatibility, planInstanceSetup } from '../content/api';
import { cachedView, fetchView } from '../create/catalog';
import { loaderBuilds } from '../create/api';
import { createInstance, type CreateInstanceArgs } from '../create/create-instance';
import { defaultIconFor, defaultNameFor, type LoaderKey } from '../create/defaults';
import { sourceIdFromLoaderKey } from '../create/versions';
import { kind } from '../discover/state';
import type { ResolutionSelection } from '../generated/ResolutionSelection';

export const LOADERS = ['fabric', 'neoforge', 'forge', 'quilt'] as const;
export const VERSIONS = ['1.20.1', '1.16.5', '1.12.2', '1.8.9', 'more'] as const;

export interface FirstGame {
  pick: 'plain' | 'shaders' | 'mods' | 'pack' | 'old';
  loader: (typeof LOADERS)[number];
  version: (typeof VERSIONS)[number];
}

/** Iris and Complementary Unbound. A new instance with both starts with the pack already on. */
const SHADERS: ResolutionSelection[] = [
  { canonical_id: 'modrinth:YL57xq9U', kind: 'mod' },
  { canonical_id: 'modrinth:R6NEzAwj', kind: 'shader_pack' },
];

export const latestVersion = (loader: LoaderKey) =>
  cachedView(sourceIdFromLoaderKey(loader))?.versions.find((row) => row.channel === 'stable' && row.create_enabled);

/** A Minecraft version isn't creatable with a loader until one of the loader's builds is chosen for it. */
async function withLoader(loader: LoaderKey, version: string): Promise<string> {
  const { auto } = await loaderBuilds(sourceIdFromLoaderKey(loader), version);
  if (!auto.enabled) throw new Error(auto.disabled_reason ?? 'Could not choose a loader build. Try again.');
  return auto.selection_id;
}

async function create(
  loader: LoaderKey,
  args: Pick<CreateInstanceArgs, 'name' | 'selectionId' | 'setupPlanId'>,
): Promise<string | undefined> {
  const { ok, instance, error } = await createInstance({ ...args, icon: defaultIconFor(loader), accent: '' });
  if (!ok) throw new Error(error);
  return instance?.id;
}

async function install(loader: LoaderKey, version?: string): Promise<string | undefined> {
  const source = sourceIdFromLoaderKey(loader);
  if (!cachedView(source)?.versions.length) await fetchView(source);
  const row = version
    ? cachedView(source)?.versions.find((item) => item.minecraft_version_id === version && item.create_enabled)
    : latestVersion(loader);
  if (!row) throw new Error('Could not load Minecraft versions. Check your connection and try again.');
  const name = defaultNameFor(loader, row.display_name);
  return loader === 'vanilla'
    ? create(loader, { name: `Minecraft ${name}`, selectionId: row.selection_id })
    : create(loader, { name, selectionId: await withLoader(loader, row.minecraft_version_id) });
}

async function installWithShaders(): Promise<void> {
  const { candidates } = await contentCompatibility(SHADERS);
  const fit = candidates.find(
    ({ loader, complete, game_version }) => loader === 'fabric' && complete && /^[\d.]+$/.test(game_version),
  );
  if (!fit) throw new Error('No Minecraft version runs these shaders right now.');
  const { plan_id, selection_id, plan } = await planInstanceSetup(
    await withLoader('fabric', fit.game_version),
    { kind: 'draft', loader: fit.loader, game_version: fit.game_version },
    SHADERS,
  );
  if (!plan_id) throw new Error(plan.conflicts[0]?.detail ?? 'Could not prepare the shaders. Try again.');
  await create('fabric', { name: 'Minecraft with shaders', selectionId: selection_id, setupPlanId: plan_id });
}

/** Does what the open picture said, and leaves the window where that choice continues. */
export async function startFirstGame({ pick, loader, version }: FirstGame): Promise<void> {
  if (pick === 'plain') await install('vanilla');
  else if (pick === 'shaders') await installWithShaders();
  else if (pick === 'mods') {
    const target = await install(loader);
    kind.value = 'mod';
    navigate({ name: 'discover', target });
  } else if (pick === 'pack') {
    kind.value = 'modpack';
    navigate({ name: 'discover' });
  } else if (version === 'more') openCreate();
  else await install('vanilla', version);
}
