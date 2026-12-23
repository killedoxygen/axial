import assert from 'node:assert/strict';
import { createRequire } from 'node:module';
import { basename, dirname, relative, resolve, sep } from 'node:path';
import { before, test } from 'node:test';
import { enrichedInstance } from './wire';

/** @typedef {typeof import('../src/instances/detail/resources') & typeof import('../src/instances/detail/bulk-actions') & typeof import('../src/instances/detail/world-actions') & typeof import('../src/instances/detail/screenshot-actions') & typeof import('../src/instances/detail/mod-actions') & typeof import('../src/instances/detail/mod-provenance-cache')} ResourceActions */
/** @typedef {[method: string, path: string, body?: unknown]} ApiCall */
/** @typedef {import('../src/generated/ResolutionSelection').ResolutionSelection} ContentSelection */
/** @typedef {import('../src/instances/detail/mod-provenance-cache').ModProvenance} ModProvenance */
/**
 * @typedef {object} ResourceIo
 * @property {Parameters<typeof import('../src/app/toast').toast>[]} notices
 * @property {ApiCall[]} calls
 * @property {unknown[][]} folders
 * @property {unknown[][]} navigation
 * @property {(...args: ApiCall) => Promise<unknown>} api
 * @property {() => Promise<string | null>} choice
 * @property {() => Promise<boolean>} confirm
 * @property {typeof import('../src/ui/Dialog').prompt} prompt
 * @property {() => Promise<unknown>} list
 * @property {() => Promise<unknown>} updates
 * @property {() => Promise<unknown>} art
 * @property {(...args: Parameters<typeof import('../src/content/api').installContent>) => Promise<unknown>} install
 * @property {(...args: Parameters<typeof import('../src/content/api').uninstallContents>) => Promise<unknown>} uninstall
 * @property {typeof import('../src/launch/controller').quickPlay} launch
 * @property {() => Promise<void>} queue
 */

const frontend = basename(process.cwd()) === 'frontend' ? process.cwd() : resolve(process.cwd(), 'frontend');
const require = createRequire(resolve(frontend, 'package.json'));
const esbuildPath = require.resolve('esbuild');
const { build } = /** @type {typeof import('esbuild')} */ (require(esbuildPath));
const dependencyRoot = resolve(dirname(esbuildPath), '../../');
/** @type {Record<string, string>} */
const boundaries = {
  'launch/controller': `export const quickPlay = (...args) => io.launch(...args);`,
  'platform/transport': `export const request = (...args) => io.api(...args); export const send = (...args) => io.api(...args); export const apiResourceUrl = path => 'https://local.invalid/api/v1' + path; export const isApiError = error => error instanceof Error && error.name === 'ApiError';`,
  'app/toast': `export const toast = (...args) => io.notices.push(args); export const showError = message => io.notices.push([message, 'err']); export const errMessage = error => error instanceof Error ? error.message : String(error);`,
  'ui/Dialog': `export const prompt = (...args) => io.prompt(...args); export const showChoice = (...args) => io.choice(...args); export const showConfirm = (...args) => io.confirm(...args);`,
  'content/api': `export const listInstanceContent = (...args) => io.list(...args); export const getInstanceContentArt = (...args) => io.art(...args); export const checkContentUpdates = (...args) => io.updates(...args); export const installContent = (...args) => io.install(...args); export const uninstallContents = (...args) => io.uninstall(...args); export const requiredRefusal = error => error && error.status === 409 && error.payload && 'required_by' in error.payload ? error.payload : null;`,
  'install/queue': `export const applyInstallQueueResponse = (...args) => io.queue(...args);`,
  'app/route': `export const route = {value:{name:'home'}}; export const navigate = (...args) => io.navigation.push(args);`,
  'instances/detail/instance-actions': `export const openInstanceFolder = (...args) => io.folders.push(args);`,
};
const sourceRoot = resolve(frontend, 'src');
let bundleText = '';
before(async () => {
  const bundle = await build({
    stdin: {
      contents: [
        'resources',
        'bulk-actions',
        'world-actions',
        'screenshot-actions',
        'mod-actions',
        'mod-provenance-cache',
      ]
        .map((name) => `export * from './src/instances/detail/${name}';`)
        .join('\n'),
      resolveDir: frontend,
    },
    bundle: true,
    write: false,
    platform: 'node',
    format: 'cjs',
    nodePaths: [dependencyRoot],
    logLevel: 'silent',
    plugins: [
      {
        name: 'resource-io-boundaries',
        setup(builder) {
          builder.onResolve({ filter: /^\./ }, (args) => {
            const key = relative(sourceRoot, resolve(args.resolveDir, args.path)).split(sep).join('/');
            return Object.prototype.hasOwnProperty.call(boundaries, key)
              ? { path: key, namespace: 'boundary' }
              : undefined;
          });
          builder.onLoad({ filter: /./, namespace: 'boundary' }, (args) => ({ contents: boundaries[args.path] }));
        },
      },
    ],
  });
  assert.ok(bundle.outputFiles);
  bundleText = bundle.outputFiles[0].text;
});

/** @param {Partial<ResourceIo>} [overrides] */
function setup(overrides = {}) {
  /** @type {ResourceIo} */
  const io = {
    notices: [],
    calls: [],
    folders: [],
    navigation: [],
    api: async (...args) => {
      io.calls.push(args);
      return { status: 'ok' };
    },
    choice: async () => 'delete',
    confirm: async () => true,
    prompt: async () => null,
    list: async () => ({ entries: [] }),
    updates: async () => ({ updates: [] }),
    art: async () => ({ art: [] }),
    install: async () => ({ accepted: true }),
    uninstall: async () => ({ accepted: true }),
    launch: async () => undefined,
    queue: async () => undefined,
    ...overrides,
  };
  const module = { exports: {} };
  assert.ok(bundleText, 'Resource actions were bundled by the setup hook');
  new Function('module', 'exports', 'require', 'io', bundleText)(module, module.exports, require, io);
  return { actions: /** @type {ResourceActions} */ (module.exports), io };
}

/** @template T @returns {{ promise: Promise<T>, resolve: (value: T) => void, reject: (reason: unknown) => void }} */
function deferred() {
  /** @type {((value: T) => void) | undefined} */
  // Promise executors run synchronously before this helper returns.
  let resolve;
  /** @type {((reason: unknown) => void) | undefined} */
  let reject;
  /** @type {Promise<T>} */
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  assert.ok(resolve);
  assert.ok(reject);
  return { promise, resolve, reject };
}

/** @type {import('../src/generated/EnrichedInstance').EnrichedInstance} */
const instance = enrichedInstance({
  id: 'instance A',
  name: 'Resource fixture',
  version_id: 'fixture',
  version_display: {
    loader_key: 'vanilla',
    loader_label: 'Vanilla',
    minecraft_label: 'Fixture',
    loader_version_label: '',
    loader_detail_label: '',
    summary_label: 'Fixture',
    supports_mods: true,
  },
});
test('the world menu forwards only an explicitly supported destination', () => {
  /** @type {Parameters<ResourceIo['launch']>[]} */
  const calls = [];
  const { actions } = setup({
    launch: async (...args) => {
      calls.push(args);
    },
  });
  const world = 'My World';
  const unavailable = actions.worldMenuItems(instance, world, () => {});
  assert.ok(!unavailable.some((item) => item.label === 'Play world'));
  const ready = { ...instance, launch_action: { ...instance.launch_action, quick_play: true } };
  const button = actions.worldMenuItems(ready, world, () => {}).find((item) => item.label === 'Play world');
  assert.ok(button);
  button.onSelect();
  assert.deepEqual(calls, [[ready, { kind: 'world', name: world }]]);
});

const shot = { name: 'photo #1.png', size: 25, modified_at: '2026-09-08T12:00:00Z' };

/** @param {string} name @param {boolean} [enabled] @returns {import('../src/generated/InstanceModInfo').InstanceModInfo} */
function mod(name, enabled = true) {
  return { name, enabled, size: 25, modified_at: shot.modified_at };
}

/** @param {ResourceActions} actions @returns {string} */
function mutationError(actions) {
  const state = actions.resourceMutationState(instance.id);
  assert.equal(state.status, 'error');
  assert.ok(state.status === 'error');
  return state.error;
}

test('cancelled screenshot deletion never submits or clears selection', async () => {
  const { actions, io } = setup({ choice: async () => null });
  let done = 0;
  await actions.deleteScreenshots(instance, [shot], () => done++);
  assert.equal(io.calls.length, 0);
  assert.equal(done, 0);
  assert.equal(actions.resourceMutationState(instance.id).status, 'idle');
});

test('pending confirmation refuses duplicate actions on the same instance only', async () => {
  const confirm = deferred();
  const { actions, io } = setup({ choice: () => confirm.promise });
  const first = actions.deleteScreenshots(instance, [shot], () => undefined);
  assert.equal(actions.resourceMutationState(instance.id).status, 'pending');
  await actions.setModEnabled(instance, mod('a.jar'), () => undefined);
  await actions.setModEnabled({ ...instance, id: 'other' }, mod('b.jar'), () => undefined);
  assert.deepEqual(
    io.calls.map((call) => call[1]),
    ['/instances/other/mods/b.jar'],
  );
  confirm.resolve(null);
  await first;
});

test('backend refusal preserves screenshot selection and lightbox success callbacks', async () => {
  const { actions, io } = setup({
    api: async () => {
      throw Object.assign(new Error('Instance is running'), { name: 'ApiError', status: 409 });
    },
  });
  let done = 0;
  let refreshed = 0;
  await actions.deleteScreenshots(
    instance,
    [shot],
    () => done++,
    () => refreshed++,
  );
  assert.equal(done, 0);
  assert.equal(refreshed, 1);
  assert.equal(actions.resourceMutationState(instance.id).status, 'error');
  assert.match(mutationError(actions), /Deletion confirmed for 0 of 1.*Instance is running/);
  assert.equal(
    io.notices.some(([message]) => message === 'Screenshot deleted'),
    false,
  );
});

test('partial world deletion stops at first failure and refreshes without clearing remaining selection', async () => {
  /** @type {ApiCall[]} */
  const calls = [];
  const { actions } = setup({
    api: async (...args) => {
      calls.push(args);
      if (calls.length === 2) throw new Error('Disk unavailable');
      return { status: 'ok' };
    },
  });
  let done = 0;
  let refreshed = 0;
  await actions.deleteWorlds(
    instance,
    ['first', 'second', 'third'],
    () => done++,
    () => refreshed++,
  );
  assert.equal(done, 0);
  assert.equal(refreshed, 1);
  assert.equal(calls.length, 2);
  assert.match(mutationError(actions), /Deletion confirmed for 1 of 3.*Disk unavailable/);
});

test('lost bulk deletion responses report only confirmed outcomes without replaying', async () => {
  for (const lostResponseAt of [0, 1]) {
    const worlds = new Set(['first', 'second', 'third']);
    /** @type {ApiCall[]} */
    const calls = [];
    const { actions, io } = setup({
      api: async (...args) => {
        calls.push(args);
        assert.equal(args[0], 'DELETE');
        const name = args[1].split('/').pop();
        assert.ok(name && worlds.delete(name));
        if (calls.length === lostResponseAt + 1) throw new TypeError('Response lost');
        return { status: 'ok' };
      },
    });
    let completed = 0;
    let refreshed = 0;
    await actions.deleteWorlds(
      instance,
      ['first', 'second', 'third'],
      () => completed++,
      () => refreshed++,
    );
    assert.deepEqual([...worlds], lostResponseAt === 0 ? ['second', 'third'] : ['third']);
    assert.equal(calls.length, lostResponseAt + 1);
    assert.equal(completed, 0);
    assert.equal(refreshed, 1);
    assert.match(mutationError(actions), new RegExp(`Deletion confirmed for ${lostResponseAt} of 3\\.`));
    assert.match(mutationError(actions), /Refresh the list before trying again.*Response lost/);
    assert.equal(io.notices.length, 1);
    assert.equal(io.notices[0][1], 'err');
  }
});

test('successful bulk deletion submits exact encoded names and clears selection once', async () => {
  const { actions, io } = setup();
  let done = 0;
  await actions.deleteScreenshots(instance, [shot, { ...shot, name: '../untrusted.png' }], () => done++);
  assert.deepEqual(
    io.calls.map((call) => call.slice(0, 2)),
    [
      ['DELETE', '/instances/instance%20A/screenshots/photo%20%231.png'],
      ['DELETE', '/instances/instance%20A/screenshots/..%2Funtrusted.png'],
    ],
  );
  assert.equal(done, 1);
  assert.equal(actions.resourceMutationState(instance.id).status, 'idle');
});

test('screenshot rename uses the backend name and retains file-kind validation', async () => {
  /** @type {((value: string) => string | null) | undefined} */
  let validation;
  const { actions, io } = setup({
    prompt: async (_message, _name, options) => {
      validation = options?.validate;
      return 'draft.jpeg';
    },
    api: async (...args) => {
      io.calls.push(args);
      return { status: 'ok', name: 'confirmed.jpeg' };
    },
  });
  let selected;
  await actions.renameScreenshot(instance, 'old.jpg', (name) => {
    selected = name;
  });
  assert.equal(selected, 'confirmed.jpeg');
  assert.ok(validation);
  assert.equal(validation('photo.jpeg'), null);
  const changedFileType = validation('photo.png');
  const unsupportedFileType = validation('photo.txt');
  assert.ok(changedFileType);
  assert.ok(unsupportedFileType);
  assert.match(changedFileType, /same screenshot file type/);
  assert.match(unsupportedFileType, /PNG, JPG, JPEG, or WEBP/);
  assert.deepEqual(io.calls[0], ['PUT', '/instances/instance%20A/screenshots/old.jpg', { name: 'draft.jpeg' }]);
});

test('world backup reports where its receipt says the backup went', async () => {
  const { actions, io } = setup();
  let done = 0;
  io.api = async () => ({ status: 'ok', backup: 'My World.zip', location: 'backups/My World.zip' });
  await actions.backupWorld(instance, 'My World', () => done++);
  assert.equal(done, 1);
  assert.equal(io.notices[io.notices.length - 1][0], 'World backed up to backups/My World.zip');
});

test('bulk enable only changes selected mods whose state differs', async () => {
  const { actions, io } = setup();
  let done = 0;
  await actions.setModsEnabled(instance, [mod('a.jar'), mod('b.jar.disabled', false)], true, () => done++);
  assert.deepEqual(io.calls, [['PUT', '/instances/instance%20A/mods/b.jar.disabled', { enabled: true }]]);
  assert.equal(done, 1);
});

test('mixed mod deletion routes managed entries through content ownership', async () => {
  /** @type {Parameters<ResourceIo['uninstall']>[]} */
  const removals = [];
  const { actions, io } = setup({
    uninstall: async (...args) => {
      removals.push(args);
      return {};
    },
  });
  await actions.deleteMods(
    instance,
    [mod('managed.jar.disabled', false), mod('local.jar')],
    () => undefined,
    new Map([
      [
        'managed.jar',
        {
          canonical_id: 'modrinth:owned',
          kind: 'mod',
          provider: 'modrinth',
          project_id: 'owned',
          version_id: 'current',
          filename: 'managed.jar',
          enabled: false,
        },
      ],
    ]),
  );
  assert.deepEqual(removals, [[instance.id, ['modrinth:owned']]]);
  assert.deepEqual(io.calls, [['DELETE', '/instances/instance%20A/mods/local.jar']]);
});

test('failed mod update queue preserves accepted batch count without resubmitting', async () => {
  /** @type {ContentSelection[][]} */
  const submissions = [];
  const { actions } = setup({
    install: async (_id, items) => {
      submissions.push(items);
      if (submissions.length === 2) throw new Error('Provider unavailable');
      return {};
    },
  });
  await actions.applyModUpdates(
    instance,
    Array.from({ length: 45 }, (_, index) => ({
      canonical_id: `modrinth:${index}`,
      kind: 'mod',
      current_version_id: 'current',
      latest_version_id: `v${index}`,
      latest_version_number: `v${index}`,
      latest_channel: /** @type {const} */ ('release'),
    })),
  );
  assert.deepEqual(
    submissions.map((items) => items.length),
    [40, 5],
  );
  assert.match(mutationError(actions), /Queued 40 of 45.*Provider unavailable/);
});

/** @param {string} id @param {string} filename @param {string[]} [requiredBy] */
function managed(id, filename, requiredBy) {
  return {
    canonical_id: id,
    title: filename.replace(/\.jar$/, ''),
    kind: /** @type {const} */ ('mod'),
    provider: /** @type {const} */ ('modrinth'),
    project_id: id,
    version_id: 'current',
    filename,
    enabled: true,
    ...(requiredBy ? { required_by: requiredBy } : {}),
  };
}

test('disabling a mod others need offers to disable them together', async () => {
  /** @type {unknown[][]} */
  const choices = [];
  const { actions, io } = setup({
    api: async (...args) => {
      io.calls.push(args);
      if (io.calls.length === 1) {
        throw Object.assign(new Error('Sodium Extra needs Sodium.'), {
          name: 'ApiError',
          status: 409,
          payload: {
            error: 'Sodium Extra needs Sodium.',
            required_by: [{ canonical_id: 'modrinth:extra', title: 'Sodium Extra' }],
          },
        });
      }
      return { status: 'ok' };
    },
    choice: async (...args) => {
      choices.push(args);
      return 'all';
    },
  });
  let done = 0;
  await actions.setModEnabled(instance, mod('sodium.jar'), () => done++, 'Sodium');
  assert.deepEqual(io.calls, [
    ['PUT', '/instances/instance%20A/mods/sodium.jar', { enabled: false }],
    ['PUT', '/instances/instance%20A/mods/sodium.jar', { enabled: false, with_dependents: true }],
  ]);
  assert.equal(done, 1);
  assert.match(String(choices[0]?.[0]), /Disabling Sodium will break Sodium Extra\. Disable both\?/);
  assert.deepEqual(choices[0]?.[2], { title: 'Sodium Extra needs Sodium' });

  const declined = setup({ api: io.api, choice: async () => null });
  io.calls.length = 0;
  await declined.actions.setModEnabled(instance, mod('sodium.jar'), () => done++, 'Sodium');
  assert.equal(io.calls.length, 1);
  assert.equal(done, 1);
});

test('bulk disable sends dependents before what they need', async () => {
  const { actions, io } = setup({
    list: async () => ({
      entries: [managed('modrinth:sodium', 'sodium.jar', ['modrinth:extra']), managed('modrinth:extra', 'extra.jar')],
    }),
  });
  await actions.setModsEnabled(instance, [mod('sodium.jar'), mod('extra.jar')], false, () => undefined);
  assert.deepEqual(
    io.calls.map((call) => call[1]),
    ['/instances/instance%20A/mods/extra.jar', '/instances/instance%20A/mods/sodium.jar'],
  );
});

test('removing a mod others need names them and removes them together only when confirmed', async () => {
  /** @type {Parameters<ResourceIo['uninstall']>[]} */
  const removals = [];
  /** @type {unknown[][]} */
  const choices = [];
  const sodium = managed('modrinth:sodium', 'sodium.jar', ['modrinth:extra']);
  const { actions } = setup({
    list: async () => ({ entries: [sodium, managed('modrinth:extra', 'extra.jar')] }),
    uninstall: async (...args) => {
      removals.push(args);
      return {};
    },
    choice: async (...args) => {
      choices.push(args);
      return choices.length === 1 ? 'all' : null;
    },
  });
  await actions.removeManagedMod(instance, sodium);
  assert.deepEqual(removals, [[instance.id, ['modrinth:sodium', 'modrinth:extra']]]);
  assert.match(String(choices[0]?.[0]), /extra depends on it/);
  assert.deepEqual(choices[0]?.[2], { title: 'Other mods need sodium', cancelText: 'Keep sodium' });
  await actions.removeManagedMod(instance, sodium);
  assert.equal(removals.length, 1);
});

test('update all leaves modpack members alone and a single member update asks first', async () => {
  /** @type {ContentSelection[][]} */
  const submissions = [];
  let confirmed = false;
  const { actions } = setup({
    install: async (_id, items) => {
      submissions.push(items);
      return {};
    },
    confirm: async () => confirmed,
  });
  const update = (/** @type {string} */ id, /** @type {boolean} */ member) => ({
    canonical_id: `modrinth:${id}`,
    title: id,
    kind: /** @type {const} */ ('mod'),
    current_version_id: 'current',
    latest_version_id: `${id}-next`,
    latest_version_number: 'next',
    latest_channel: /** @type {const} */ ('release'),
    ...(member ? { pack: { canonical_id: 'modrinth:pack', title: 'Pack' } } : {}),
  });
  assert.deepEqual(
    actions.bulkModUpdates([update('own', false), update('member', true)]).map((item) => item.canonical_id),
    ['modrinth:own'],
  );
  await actions.applyModUpdates(instance, [update('own', false), update('member', true)]);
  await actions.applyModUpdates(instance, [update('member', true)]);
  confirmed = true;
  await actions.applyModUpdates(instance, [update('member', true)]);
  assert.deepEqual(
    submissions.map((items) => items.map((item) => item.canonical_id)),
    [['modrinth:own'], ['modrinth:member']],
  );
});

test('cache eviction cannot let a prior provenance request replace the next incarnation', () => {
  const { actions } = setup();
  const stale = actions.beginModProvenanceRefresh(instance.id);
  actions.clearModProvenance(instance.id);
  const current = actions.beginModProvenanceRefresh(instance.id);
  assert.notEqual(stale, current);
  assert.equal(actions.isCurrentModProvenanceRefresh(instance.id, stale), false);
  assert.equal(actions.isCurrentModProvenanceRefresh(instance.id, current), true);
});

test('failed update check retains listed mod details and an explicit failure', async () => {
  const { actions } = setup({
    list: async () => ({ entries: [{ kind: 'mod', filename: 'a.jar', canonical_id: 'modrinth:a' }] }),
    updates: async () => {
      throw new Error('Offline');
    },
  });
  /** @type {ModProvenance[]} */
  const states = [];
  await actions.fetchModProvenance(instance.id, (state) => states.push(state));
  const latest = states[states.length - 1];
  assert.equal(latest.entries.get('a.jar')?.canonical_id, 'modrinth:a');
  assert.equal(latest.updates.size, 0);
  assert.ok(latest.updateError);
  assert.match(latest.updateError, /Could not check mod updates: Offline/);
});

test('a project is asked for its picture once, and an unanswered request is asked again', async () => {
  const pages = ['modrinth:a', 'modrinth:b'];
  let asked = 0;
  const { actions } = setup({
    list: async () => ({
      entries: pages.map((id) => ({ kind: 'mod', filename: `${id.slice(-1)}.jar`, canonical_id: id })),
    }),
    art: async () => {
      if (++asked === 1) throw new Error('Offline');
      return { art: [{ canonical_id: 'modrinth:a', url: 'https://cdn.example/a.png' }] };
    },
  });
  const pictures = () => {
    const provenance = actions.cachedModProvenance(instance.id);
    assert.ok(provenance);
    return ['a.jar', 'b.jar'].map((file) => actions.artFor(provenance, provenance.entries.get(file), undefined));
  };
  await actions.fetchModProvenance(instance.id, () => {});
  assert.deepEqual(pictures(), [undefined, undefined]);
  await actions.fetchModProvenance(instance.id, () => {});
  await actions.fetchModProvenance(instance.id, () => {});
  assert.deepEqual(pictures(), ['https://cdn.example/a.png', undefined]);
  assert.equal(asked, 2);
});

test('late provenance update failure cannot replace newer instance details', async () => {
  const oldUpdates = deferred();
  let checks = 0;
  const { actions } = setup({ updates: async () => (++checks === 1 ? oldUpdates.promise : { updates: [] }) });
  /** @type {ModProvenance[]} */
  const states = [];
  const first = actions.fetchModProvenance(instance.id, (state) => states.push(state));
  await Promise.resolve();
  await actions.fetchModProvenance(instance.id, (state) => states.push(state));
  const before = states.length;
  oldUpdates.reject(new Error('Stale error'));
  await first;
  assert.equal(states.length, before);
  const cached = actions.cachedModProvenance(instance.id);
  assert.ok(cached);
  assert.equal(cached.updateError, undefined);
});

test('screenshot media remains scoped to independently encoded instance and file names', () => {
  const { actions } = setup();
  assert.equal(
    actions.screenshotFileUrl({ ...instance, id: 'id/other' }, 'shot?#.png'),
    'https://local.invalid/api/v1/instances/id%2Fother/screenshots/shot%3F%23.png/file',
  );
});
