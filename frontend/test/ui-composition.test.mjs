import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, isApiError, loadSource as load, requireDependency } from './source';

/**
 * @typedef {import('../src/generated/ConfigView').ConfigView} Config
 */

const signals = /** @type {typeof import('@preact/signals')} */ (requireDependency('@preact/signals'));
const jsxRuntime = /** @type {typeof import('preact/jsx-runtime')} */ (requireDependency('preact/jsx-runtime'));
/** @template T @param {T} value */
const signal = (value) => signals.signal(value);

/**
 * @param {string} path
 * @param {Record<string, unknown>} [stubs]
 * @param {Record<string, unknown>} [globals]
 * @returns {any}
 */
function loadSource(path, stubs = {}, globals = {}) {
  return load(
    path.replace(/^src\//, ''),
    { '@preact/signals': signals, 'preact/jsx-runtime': jsxRuntime, ...stubs },
    { Date, console: { error() {}, warn() {} }, ...globals },
  );
}

/** @param {Partial<Config>} [patch] @returns {Config} */
function configSnapshot(patch = {}) {
  return {
    revision: 7,
    max_memory_mb: 4096,
    min_memory_mb: 512,
    java_path_override: '',
    window_width: 0,
    window_height: 0,
    jvm_preset: '',
    performance_mode: 'managed',
    onboarding_done: false,
    telemetry_enabled: false,
    discord_rpc_enabled: true,
    discord_rpc_onboarding_seen: false,
    music_enabled: null,
    music_volume: null,
    music_track: 0,
    ...patch,
  };
}

/** @param {{ lostReply?: boolean, nativeInvoke?: (command: string) => Promise<unknown> }} [options] */
function accountHarness({ lostReply = false, nativeInvoke } = {}) {
  const disabled = { enabled: false };
  /** @type {import('../src/generated/AccountView').AccountView} */
  let account = {
    account_id: 'offline-before',
    kind: 'offline',
    display_name: 'Player',
    active: true,
    online_mode_ready: false,
    online_action: disabled,
    refresh_action: disabled,
    profile_sync_action: disabled,
    skin_action: disabled,
  };
  /** @type {Array<[string, string, unknown]>} */
  const calls = [];
  /** @type {Array<Parameters<typeof import('../src/app/toast').toast>>} */
  const toasts = [];
  /**
   * @param {string} method
   * @param {string} path
   * @param {{username: string}} [patch]
   */
  const api = async (method, path, patch) => {
    calls.push([method, path, patch]);
    if (method === 'PATCH') {
      assert.ok(patch);
      account = { ...account, account_id: 'offline-after', display_name: patch.username };
      if (lostReply) throw new Error('Account response lost');
    }
    return { sign_in_available: !!nativeInvoke, accounts: [account] };
  };
  const accountState = /** @type {typeof import('../src/accounts/snapshot')} */ (
    loadSource('src/accounts/snapshot.ts')
  );
  const machine = /** @type {typeof import('../src/accounts/state')} */ (
    loadSource('src/accounts/state.ts', {
      'accounts/snapshot': accountState,
      'app/route': { showOnboardingOverlay: signal(false) },
      'platform/transport': { isApiError },
      'platform/native': nativeInvoke
        ? loadSource('src/platform/native.ts', {}, { window: { __TAURI__: { core: { invoke: nativeInvoke } } } })
        : {},
      'accounts/player-name': { promptPlayerName: async () => 'Renamed' },
      'accounts/player-skin': { moveAccountSkin() {}, forgetAccountSkin() {} },
      'app/toast': {
        toast: /** @param {Parameters<typeof import('../src/app/toast').toast>} args */ (...args) => toasts.push(args),
      },
      'ui/Dialog': {},
      'accounts/api': apiModule('accounts/api.ts', /** @type {any} */ (api)),
    })
  );
  return {
    machine,
    calls,
    toasts,
    /** @param {Partial<typeof account>} change */
    change(change) {
      account = { ...account, ...change };
    },
  };
}

/** @param {typeof import('../src/accounts/state')} machine */
function activeAccount(machine) {
  const account = machine.activeAccount();
  assert.ok(account);
  return account;
}

test('a renamed player is shown from the answer of the command', async () => {
  const { machine, calls, toasts } = accountHarness();
  await machine.refreshAccountsData();
  assert.equal(await machine.renameOfflineAccount(activeAccount(machine)), true);
  assert.equal(activeAccount(machine).account_id, 'offline-after');
  assert.equal(activeAccount(machine).display_name, 'Renamed');
  assert.equal(machine.accountsNotice.value, null);
  assert.deepEqual(
    calls.map(([method, path]) => [method, path]),
    [
      ['GET', '/accounts'],
      ['PATCH', '/accounts/offline-before'],
    ],
  );
  assert.equal(toasts.length, 1);
});

test('a lost account reply shows what was committed without repeating the change', async () => {
  const { machine, calls, toasts } = accountHarness({ lostReply: true });
  await machine.refreshAccountsData();
  assert.equal(await machine.renameOfflineAccount(activeAccount(machine)), false);
  assert.equal(activeAccount(machine).account_id, 'offline-after');
  assert.equal(calls.filter(([method]) => method === 'PATCH').length, 1);
  assert.match(machine.accountsNotice.value ?? '', /Account response lost/);
  assert.deepEqual(toasts, []);
});

test('native Microsoft sign-in preserves audited refusal causes through the accounts caller', async () => {
  for (const message of [
    'Microsoft sign-in timed out.',
    'Microsoft sign-in services are unavailable (HTTP 503)',
    'Secure credential storage is unavailable.',
  ]) {
    /** @type {string[]} */
    const commands = [];
    const { machine, calls, toasts } = accountHarness({
      nativeInvoke: async (command) => {
        commands.push(command);
        throw message;
      },
    });
    await machine.refreshAccountsData();
    assert.equal(machine.microsoftSignInAvailable(), true);
    const before = JSON.stringify(machine.accountsSnapshot.value);
    assert.equal(await machine.signInWithMicrosoftAccount(), false);
    assert.deepEqual(commands, ['microsoft_sign_in']);
    assert.equal(machine.accountsNotice.value, message);
    assert.equal(machine.accountsOp.value, null);
    assert.equal(JSON.stringify(machine.accountsSnapshot.value), before);
    assert.ok(calls.every(([method]) => method === 'GET'));
    assert.deepEqual(toasts, []);
  }
});

test('unexpected native Microsoft rejection shapes cannot expose transport details', async () => {
  for (const reason of [
    new Error('private transport detail'),
    '',
    '  ',
    null,
    {
      get message() {
        throw new Error('unexpected message access');
      },
      toString() {
        throw new Error('unexpected coercion');
      },
    },
  ]) {
    let invocations = 0;
    const { machine, calls, toasts } = accountHarness({
      nativeInvoke: async () => {
        invocations++;
        throw reason;
      },
    });
    await machine.refreshAccountsData();
    assert.equal(machine.microsoftSignInAvailable(), true);
    const before = JSON.stringify(machine.accountsSnapshot.value);
    assert.equal(await machine.signInWithMicrosoftAccount(), false);
    assert.equal(invocations, 1);
    assert.equal(machine.accountsNotice.value, 'Microsoft sign-in could not be completed.');
    assert.equal(machine.accountsOp.value, null);
    assert.equal(JSON.stringify(machine.accountsSnapshot.value), before);
    assert.ok(calls.every(([method]) => method === 'GET'));
    assert.deepEqual(toasts, []);
  }
});

test('a closed sign-in window changes nothing and a finished one needs an account that can play', async () => {
  let signedIn = false;
  const { machine, change, toasts } = accountHarness({
    nativeInvoke: async (command) => {
      assert.equal(command, 'microsoft_sign_in');
      return signedIn;
    },
  });
  await machine.refreshAccountsData();
  assert.equal(await machine.signInWithMicrosoftAccount(), false);
  assert.equal(machine.accountsNotice.value, null);
  assert.equal(machine.accountsOp.value, null);
  signedIn = true;
  assert.equal(await machine.signInWithMicrosoftAccount(), false);
  assert.equal(machine.accountsNotice.value, 'Microsoft sign-in completed, but account state is unavailable.');
  assert.deepEqual(toasts, []);
  change({ kind: 'microsoft', online_mode_ready: true });
  assert.equal(await machine.signInWithMicrosoftAccount(), true);
  assert.equal(activeAccount(machine).kind, 'microsoft');
  assert.equal(toasts.length, 1);
});

test('the launcher opens with its state, says when it cannot and opens on another try', async () => {
  const store = /** @type {typeof import('../src/app/store')} */ (loadSource('src/app/store.ts'));
  let reads = 0;
  let fail = true;
  /** @type {any} */
  const call = async (/** @type {string} */ method, /** @type {string} */ path) => {
    assert.equal(method, 'GET');
    reads++;
    if (path === '/config') return configSnapshot({ onboarding_done: true });
    if (path === '/status') return { version: '0.4.0-rc.2', dev_mode: true, warnings: [] };
    throw new Error('Unavailable');
  };
  const { startApplicationBootstrap } = loadSource(
    'src/app/bootstrap.ts',
    {
      'platform/transport': { initializeApiBase: async () => {}, isApiError },
      'app/App': { preloadDeferredViews() {} },
      'app/live': {
        followChanges: async () => {
          if (fail) throw new Error('State unavailable');
        },
      },
      'settings/api': apiModule('settings/api.ts', call),
      'music/api': apiModule('music/api.ts', call),
      'music/music': { Music: { setFileCount() {}, applyConfig() {}, enabled: false } },
      'app/sound': { Sound: { warmup: async () => {} }, bindButtonSounds() {} },
      'accounts/state': { refreshAccountsData: async () => {} },
      'app/local-state': { local: { route: { name: 'home' } }, loadLocalState: async () => {} },
      'app/store': store,
      'settings/state': loadSource('src/settings/state.ts'),
      'app/theme': { applyTheme() {} },
      'app/toast': { errMessage: (/** @type {Error} */ error) => error.message },
      'app/route': { route: signal({ name: 'home' }), showOnboardingOverlay: signal(false) },
      'update/updater': { scheduleAutoUpdateCheck() {} },
      'home/HomeView': { warmHome: async () => {} },
    },
    { window: { setTimeout, clearTimeout } },
  );
  const first = startApplicationBootstrap();
  assert.equal(startApplicationBootstrap(), first);
  await first;
  assert.equal(store.bootstrapState.value, 'error');
  assert.deepEqual({ ...store.bootstrapError.value }, { connected: false, message: 'State unavailable' });
  assert.equal(reads, 4);
  fail = false;
  await startApplicationBootstrap();
  assert.equal(store.bootstrapState.value, 'ready');
  assert.equal(store.bootstrapError.value, null);
  assert.equal(store.appVersion.value, '0.4.0-rc.2');
});
