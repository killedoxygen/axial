import type { ImportInstance } from '../generated/ImportInstance';
import type { ImportState } from '../generated/ImportState';
import type { Launcher } from '../generated/Launcher';
import type { StartImportRequest } from '../generated/StartImportRequest';

const GB = 1024 ** 3;
const names: Partial<Record<Launcher, string>> = {
  prism: 'Prism Launcher',
  modrinth: 'Modrinth App',
  curse_forge: 'CurseForge',
  minecraft: 'Minecraft Launcher',
};
// [launcher, name, loader, loader version, Minecraft, mods, worlds, GB, days since it was played, what is special]
const seeds: [Launcher, string, string, string, string, number, number, number, number, Partial<ImportInstance>?][] = [
  [
    'minecraft',
    'Latest release',
    'vanilla',
    '',
    '1.21.11',
    0,
    7,
    2.36,
    0.1,
    { notes: ["2 folders Axial doesn't know stayed behind: journeymap, schematics."] },
  ],
  ['modrinth', 'Cobblemon Official', 'fabric', '0.16.14', '1.21.1', 112, 2, 3.18, 1],
  [
    'prism',
    'Create with friends',
    'neoforge',
    '21.1.172',
    '1.21.1',
    86,
    3,
    4.71,
    3,
    { java_arguments: true, notes: ["3 mods aren't on Modrinth. They work, but Axial can't update them."] },
  ],
  [
    'curse_forge',
    'Better MC 4',
    'forge',
    '47.4.0',
    '1.20.1',
    341,
    1,
    6.42,
    9,
    { notes: ["12 mods aren't on Modrinth. They work, but Axial can't update them."] },
  ],
  ['prism', 'Fabulously Optimized', 'fabric', '0.16.14', '1.21.5', 47, 1, 0.94, 16],
  ['curse_forge', 'Prominence II', 'fabric', '0.16.10', '1.20.1', 298, 1, 7.05, 47],
  [
    'minecraft',
    'OptiFine 1.20.4',
    'vanilla',
    '',
    '1.20.4',
    0,
    1,
    0.31,
    240,
    { problem: "Axial can't install OptiFine." },
  ],
  ['prism', 'Quilt testing', 'quilt', '0.29.1', '1.21.4', 12, 0, 0.21, 0],
];

const state: ImportState = {
  looking: false,
  copying: false,
  launchers: [],
  instances: [],
  free_bytes: 182.4 * GB,
  folder_problem: null,
};

function look(): ImportState {
  const launchers = Object.entries(names) as [Launcher, string][];
  state.launchers = launchers.map(([launcher, name]) => ({ launcher, name, problem: null }));
  const byName = [...seeds].sort((a, b) => a[1].localeCompare(b[1]));
  state.instances = byName.map(
    ([launcher, name, loader, version, minecraft, mods, worlds, size, days, more], index) => ({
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
      mods_off: 0,
      worlds,
      last_played: days ? new Date(Date.now() - days * 86_400_000).toISOString() : null,
      problem: null,
      notes: [],
      progress: { state: 'none' },
      ...more,
    }),
  );
  return state;
}

/** Each call copies a little more, one instance after the other. */
function advance(bring: (one: ImportInstance) => string): ImportState {
  const one = state.instances.find(({ progress }) => ['waiting', 'copying'].includes(progress.state));
  if (!one) state.copying = false;
  else if (one.progress.state === 'copying') {
    const { copied, total } = one.progress;
    const next = copied + 0.35 * GB;
    one.progress =
      next < total ? { state: 'copying', copied: next, total } : { state: 'done', instance_id: bring(one) };
  } else one.progress = { state: 'copying', copied: 0, total: one.bytes ?? 0 };
  return state;
}

function start({ ids }: StartImportRequest): ImportState {
  for (const one of state.instances) {
    if (ids.includes(one.id)) one.progress = { state: 'waiting' };
  }
  state.copying = true;
  return state;
}

function stop(): ImportState {
  for (const one of state.instances) {
    if (['waiting', 'copying'].includes(one.progress.state)) one.progress = { state: 'stopped' };
  }
  state.copying = false;
  return state;
}

/** The import with instances of four launchers. `bring` makes the instance that came over. */
export const importHandlers = (bring: (one: ImportInstance) => string) => ({
  'GET /import': (): ImportState => advance(bring),
  'GET /import/launchers': () => look().launchers,
  'POST /import/look': look,
  'POST /import/start': (body?: unknown): ImportState => start(body as StartImportRequest),
  'POST /import/stop': stop,
});
