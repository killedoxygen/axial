import type { ImportInstance } from '../generated/ImportInstance';
import type { ImportState } from '../generated/ImportState';
import type { Launcher } from '../generated/Launcher';
import type { StartImportRequest } from '../generated/StartImportRequest';

const GB = 1024 ** 3;
const names: Partial<Record<Launcher, string>> = {
  prism: 'Prism Launcher',
  modrinth: 'Modrinth App',
  curseforge: 'CurseForge',
  minecraft: 'Minecraft Launcher',
  atlauncher: 'ATLauncher',
};
// launcher, name, loader, loader version, Minecraft, mods, worlds, GB, days since it was played
const seeds: [Launcher, string, string, string, string, number, number, number, number][] = [
  ['minecraft', 'Latest release', 'vanilla', '', '1.21.11', 0, 7, 2.36, 0.1],
  ['modrinth', 'Cobblemon Official', 'fabric', '0.16.14', '1.21.1', 112, 2, 3.18, 1],
  ['prism', 'Create with friends', 'neoforge', '21.1.172', '1.21.1', 86, 3, 4.71, 3],
  ['curseforge', 'Better MC 4', 'forge', '47.4.0', '1.20.1', 341, 1, 6.42, 9],
  ['prism', 'Fabulously Optimized', 'fabric', '0.16.14', '1.21.5', 47, 1, 0.94, 16],
  ['curseforge', 'Prominence II', 'fabric', '0.16.10', '1.20.1', 298, 1, 7.05, 47],
  ['atlauncher', 'SkyFactory 4', 'forge', '14.23.5.2860', '1.12.2', 214, 2, 1.62, 130],
  ['prism', 'Old PvP', 'vanilla', '', '1.12.2', 9, 0, 0.18, 240],
  ['prism', 'Quilt testing', 'quilt', '0.29.1', '1.21.4', 12, 0, 0.21, 0],
];
const special: Record<string, Partial<ImportInstance>> = {
  'Latest release': { notes: ["2 folders Axial doesn't know stayed behind: journeymap, schematics."] },
  'Create with friends': {
    java_arguments: true,
    notes: ["3 mods aren't on Modrinth. They work, but Axial can't update them."],
  },
  'Better MC 4': { notes: ["12 mods aren't on Modrinth. They work, but Axial can't update them."] },
  'Old PvP': { problem: "Axial can't install LiteLoader." },
};

let asked = false;
const state: ImportState = {
  looking: false,
  copying: false,
  launchers: [],
  instances: [],
  free_bytes: 182.4 * GB,
  folder_problem: null,
};

const launchers = (): ImportState['launchers'] =>
  (Object.entries(names) as [Launcher, string][]).map(([launcher, name]) => ({ launcher, name, problem: null }));

function look(): void {
  asked = true;
  state.launchers = launchers();
  const byName = [...seeds].sort((a, b) => a[1].localeCompare(b[1]));
  state.instances = byName.map(([launcher, name, loader, version, minecraft, mods, worlds, size, days], index) => ({
    id: index + 1,
    launcher,
    name,
    picture: false,
    minecraft,
    loader_key: loader,
    loader_version: version || null,
    java_arguments: false,
    bytes: size * GB,
    mods,
    worlds,
    last_played: days ? new Date(Date.now() - days * 86_400_000).toISOString() : null,
    problem: null,
    notes: [],
    progress: { state: 'none' },
    ...special[name],
  }));
}

export const importState = (): ImportState | null => (asked ? state : null);

let bring: (one: ImportInstance) => string;

/** Each step copies a little more, one instance after the other. False when nothing is copied. */
export function stepImport(): boolean {
  if (!state.copying) return false;
  const one = state.instances.find(({ progress }) => ['waiting', 'copying'].includes(progress.state));
  if (!one) state.copying = false;
  else if (one.progress.state === 'copying') {
    const { copied, total } = one.progress;
    const next = copied + 0.35 * GB;
    one.progress =
      next < total ? { state: 'copying', copied: next, total } : { state: 'done', instance_id: bring(one) };
  } else one.progress = { state: 'copying', copied: 0, total: one.bytes ?? 0 };
  return true;
}

function start({ ids }: StartImportRequest): void {
  for (const one of state.instances) {
    if (ids.includes(one.id)) one.progress = { state: 'waiting' };
  }
  state.copying = true;
}

function stop(): void {
  for (const one of state.instances) {
    if (['waiting', 'copying'].includes(one.progress.state)) one.progress = { state: 'stopped' };
  }
  state.copying = false;
}

/** The import with instances of a few launchers. `create` makes the instance that came over. */
export function importHandlers(create: typeof bring) {
  bring = create;
  return {
    'GET /import/launchers': launchers,
    'POST /import/look': look,
    'POST /import/start': (body?: unknown) => start(body as StartImportRequest),
    'POST /import/stop': stop,
  };
}
