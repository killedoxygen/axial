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
    account_selection_revision: 4,
    username: 'Player',
    launch_auth_mode: 'offline',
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
function accountRenameHarness({ lostReply = false, nativeInvoke } = {}) {
  const disabled = { state_id: 'offline', label: 'Offline', enabled: false };
  let account = {
    account_id: 'offline-before',
    account_revision: 2,
    profile_revision: 0,
    credential_revision: 0,
    kind: 'offline',
    display_name: 'Player',
    active: true,
    msa_authenticated: false,
    msa_refresh_available: false,
    minecraft_profile_ready: false,
    minecraft_ownership_verified: false,
    online_action: disabled,
    refresh_action: disabled,
    profile_sync_action: disabled,
    skin_action: disabled,
    view_model: { detail: 'Offline identity' },
  };
  let selectionRevision = 4;
  /** @type {Array<[string, string, unknown]>} */
  const calls = [];
  /** @type {Array<Parameters<typeof import('../src/app/toast').toast>>} */
  const toasts = [];
  const settings = /** @type {typeof import('../src/settings/state')} */ (loadSource('src/settings/state.ts'));
  settings.config.value = configSnapshot();
  /** @type {(path: string, response: unknown) => Promise<unknown>} */
  let read = async (_path, response) => response;
  /**
   * @param {string} method
   * @param {string} path
   * @param {{expected_account_revision: number, expected_selection_revision: number, username: string}} [patch]
   */
  const api = async (method, path, patch) => {
    calls.push([method, path, patch]);
    if (method === 'PATCH') {
      assert.ok(patch);
      assert.equal(patch.expected_account_revision, 2);
      assert.equal(patch.expected_selection_revision, 4);
      account = { ...account, account_id: 'offline-after', display_name: patch.username, account_revision: 3 };
      selectionRevision++;
      if (lostReply) throw new Error('Account response lost');
      return {
        status: 'account_updated',
        selection_revision: selectionRevision,
        account,
        view_model: { summary: 'Offline identity updated.' },
      };
    }
    if (method === 'POST' && path.startsWith('/auth/')) return read(path, undefined);
    if (path === '/config')
      return read(
        path,
        configSnapshot({ username: account.display_name, account_selection_revision: selectionRevision }),
      );
    if (path === '/accounts')
      return read(path, {
        revision: selectionRevision,
        selection_revision: selectionRevision,
        launch_auth_mode: 'offline',
        active_account_id: account.account_id,
        sign_in_available: !!nativeInvoke,
        accounts: [account],
      });
    throw new Error(`Unexpected account request ${method} ${path}`);
  };
  const accountsApi = apiModule('accounts/api.ts', /** @type {any} */ (api));
  const accountState = /** @type {typeof import('../src/accounts/snapshot')} */ (
    loadSource('src/accounts/snapshot.ts')
  );
  const machine = /** @type {typeof import('../src/accounts/state')} */ (
    loadSource(
      'src/accounts/state.ts',
      {
        'accounts/snapshot': accountState,
        'app/route': { showOnboardingOverlay: signal(false) },
        'settings/state': settings,
        'settings/api': apiModule('settings/api.ts', /** @type {any} */ (api)),
        'platform/transport': { isApiError },
        'platform/native': nativeInvoke
          ? loadSource('src/platform/native.ts', {}, { window: { __TAURI__: { core: { invoke: nativeInvoke } } } })
          : {},
        'accounts/player-name': { promptPlayerName: async () => 'Renamed' },
        'accounts/player-skin': { refreshAccountSkin() {}, moveAccountSkin() {}, forgetAccountSkin() {} },
        'app/toast': {
          toast: /** @param {Parameters<typeof import('../src/app/toast').toast>} args */ (...args) =>
            toasts.push(args),
        },
        'ui/Dialog': {},
        'accounts/api': accountsApi,
      },
      { console: { warn() {} } },
    )
  );
  return {
    machine,
    calls,
    toasts,
    /** @param {typeof read} next */
    read(next) {
      read = next;
    },
  };
}

/** @param {typeof import('../src/accounts/state')} machine */
function activeAccount(machine) {
  const account = machine.activeAccount();
  assert.ok(account);
  return account;
}

test('offline stage rename uses account fences and accepts the backend-generated replacement identity', async () => {
  const { machine, calls, toasts } = accountRenameHarness();
  await machine.refreshAccountsData();
  const saved = await machine.renameOfflineAccount(activeAccount(machine), 'Renamed');
  assert.equal(saved, true);
  assert.equal(activeAccount(machine).account_id, 'offline-after');
  assert.equal(activeAccount(machine).display_name, 'Renamed');
  const mutations = calls.filter(([method]) => method !== 'GET');
  assert.equal(mutations.length, 1);
  assert.equal(mutations[0][1], '/accounts/offline-before');
  assert.equal(toasts.length, 1);
});

test('switcher rename verifies the returned replacement identity after its prompt', async () => {
  const { machine, toasts } = accountRenameHarness();
  await machine.refreshAccountsData();
  await machine.renameOfflineAccount(activeAccount(machine));
  assert.equal(machine.accountsNotice.value, null);
  assert.equal(activeAccount(machine).account_id, 'offline-after');
  assert.equal(toasts.length, 1);
});

test('a lost account reply shows what was committed without repeating the change', async () => {
  const { machine, calls, toasts } = accountRenameHarness({ lostReply: true });
  await machine.refreshAccountsData();
  assert.equal(await machine.renameOfflineAccount(activeAccount(machine), 'Renamed'), false);
  assert.equal(activeAccount(machine).account_id, 'offline-after');
  assert.equal(calls.filter(([method]) => method === 'PATCH').length, 1);
  assert.match(machine.accountsNotice.value ?? '', /Account response lost/);
  assert.deepEqual(toasts, []);
});

test('Microsoft actions stay on the account and selection that opened the menu', async () => {
  const h = accountRenameHarness({
    nativeInvoke: async () => ({ status: 'authenticated', login_id: 'fixture-login' }),
  });
  const id = '12345678-1234-4234-8234-123456789abc';
  const action = { enabled: true, label: 'Update', state_id: 'ready' };
  const { machine, calls, toasts } = h;
  await machine.refreshAccountsData();
  const account = {
    ...activeAccount(machine),
    kind: /** @type {const} */ ('microsoft'),
    account_id: id,
    login_id: 'fixture-login',
    online_action: { ...action, state_id: 'online_ready' },
    refresh_action: action,
    profile_sync_action: action,
  };
  h.read(async (path, response) => {
    if (path === '/accounts')
      return { .../** @type {object} */ (response), active_account_id: id, accounts: [account] };
    if (path.startsWith('/auth/'))
      return {
        account_id: id,
        status: path === '/auth/refresh' ? 'refreshed' : 'profile_synced',
        view_model: { summary: 'Updated.' },
      };
    return response;
  });
  assert.equal((await machine.signInWithMicrosoftAccount())?.login_id, account.login_id);
  assert.equal(calls.filter(([, path]) => path === '/accounts').length, 2);
  await machine.updateMicrosoftAccount('refresh-auth', account, 3);
  assert.match(machine.accountsNotice.value || '', /account changed/);
  await machine.updateMicrosoftAccount('refresh-auth', account, 4);
  await machine.updateMicrosoftAccount('sync-profile', account, 4);
  const expected = { expected_account_id: id, expected_selection_revision: 4 };
  assert.deepEqual(structuredClone(calls.filter(([method]) => method === 'POST')), [
    ['POST', '/auth/refresh', expected],
    ['POST', '/auth/profile/sync', expected],
  ]);
  assert.equal(toasts.length, 3);
});

test('native Microsoft sign-in preserves audited refusal causes through the accounts caller', async () => {
  for (const message of [
    'Microsoft sign-in timed out.',
    'Microsoft sign-in services are unavailable (HTTP 503)',
    'Secure credential storage is unavailable.',
  ]) {
    /** @type {string[]} */
    const commands = [];
    const { machine, calls, toasts } = accountRenameHarness({
      nativeInvoke: async (command) => {
        commands.push(command);
        throw message;
      },
    });
    await machine.refreshAccountsData();
    assert.equal(machine.microsoftSignInAvailable(), true);
    const before = JSON.stringify(machine.accountsSnapshot.value);
    assert.equal(await machine.signInWithMicrosoftAccount(), null);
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
    const { machine, calls, toasts } = accountRenameHarness({
      nativeInvoke: async () => {
        invocations++;
        throw reason;
      },
    });
    await machine.refreshAccountsData();
    assert.equal(machine.microsoftSignInAvailable(), true);
    const before = JSON.stringify(machine.accountsSnapshot.value);
    assert.equal(await machine.signInWithMicrosoftAccount(), null);
    assert.equal(invocations, 1);
    assert.equal(machine.accountsNotice.value, 'Microsoft sign-in could not be completed.');
    assert.equal(machine.accountsOp.value, null);
    assert.equal(JSON.stringify(machine.accountsSnapshot.value), before);
    assert.ok(calls.every(([method]) => method === 'GET'));
    assert.deepEqual(toasts, []);
  }
});

test('native sign-in cancellation releases busy for retry without weakening DTO or selection checks', async () => {
  /** @type {unknown} */
  let response = { status: 'cancelled', login_id: null, profile_name: null, owns_minecraft_java: null };
  let invocations = 0;
  const { machine, calls, toasts } = accountRenameHarness({
    nativeInvoke: async (command) => {
      assert.equal(command, 'microsoft_sign_in');
      invocations++;
      return response;
    },
  });
  await machine.refreshAccountsData();
  assert.equal(machine.microsoftSignInAvailable(), true);
  const before = JSON.stringify(machine.accountsSnapshot.value);
  for (let attempt = 0; attempt < 2; attempt++) {
    assert.equal(await machine.signInWithMicrosoftAccount(), null);
    assert.equal(machine.accountsNotice.value, null);
    assert.equal(machine.accountsOp.value, null);
  }
  assert.equal(invocations, 2);
  response = { status: 'unexpected' };
  assert.equal(await machine.signInWithMicrosoftAccount(), null);
  assert.equal(machine.accountsNotice.value, 'Native Microsoft sign-in response was invalid.');
  response = {
    status: 'authenticated',
    login_id: 'different-login',
    profile_name: 'Different',
    owns_minecraft_java: true,
  };
  assert.equal(await machine.signInWithMicrosoftAccount(), null);
  assert.equal(machine.accountsNotice.value, 'Microsoft sign-in completed, but account state is unavailable.');
  assert.equal(machine.accountsOp.value, null);
  assert.equal(invocations, 4);
  assert.equal(JSON.stringify(machine.accountsSnapshot.value), before);
  assert.ok(calls.every(([method]) => method === 'GET'));
  assert.deepEqual(toasts, []);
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
