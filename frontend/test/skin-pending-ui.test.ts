import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, loadSource } from './source';
import type { PendingSkinStatus } from '../src/generated/PendingSkinStatus';
import type { SavedSkinsResponse } from '../src/generated/SavedSkinsResponse';
import type { WardrobeContext } from '../src/accounts/wardrobe-state';

function deferred<T>() {
  let resolveValue!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolveValue = done;
  });
  return { promise, resolve: resolveValue };
}

const settle = (): Promise<void> => new Promise((done) => setImmediate(done));
const accountA = '94d4ec3a-4a90-4d70-9e97-a5774f1c0a8a';
const accountB = '732945c2-979f-41be-8f29-ad91fc43bf60';
const failure = 'Minecraft rejected the skin change.';
const skin = {
  texture_key: 'texture-a',
  name: 'Saved skin',
  variant: 'classic' as const,
  source: 'local_upload',
  cape_id: null,
  created_at: '2026-09-08T12:00:00Z',
  updated_at: '2026-09-08T12:00:00Z',
  applied_at: null,
  byte_size: 180,
};

function pending(overrides: Partial<PendingSkinStatus> = {}): PendingSkinStatus {
  return {
    account_id: accountA,
    generation: 1,
    phase: 'queued',
    texture_key: skin.texture_key,
    due_in_ms: 10_000,
    error: null,
    ...overrides,
  };
}

function context(accountId = accountA, selectionRevision: number | null = 7): WardrobeContext {
  return { accountKey: `account:${accountId}`, selectionRevision, skinActionsEnabled: true, account: null };
}

function profileContext(selectionRevision = 7): WardrobeContext {
  return {
    ...context(accountA, selectionRevision),
    account: {
      account_id: accountA,
      display_name: 'Player',
      profile_skin: { id: 'profile-skin', variant: 'classic', url: 'https://textures.minecraft.net/texture/abc' },
      profile_cape_id: 'profile-cape',
      minecraft_profile: {
        id: accountA,
        name: 'Player',
        skins: [],
        capes: [{ id: 'profile-cape', state: 'ACTIVE', url: 'https://textures.minecraft.net/texture/def' }],
      },
    } as unknown as WardrobeContext['account'],
  };
}

type ViewNode = { type: unknown; props: Record<string, unknown> };

function nodes(tree: unknown): ViewNode[] {
  if (Array.isArray(tree)) return tree.flatMap(nodes);
  if (!tree || typeof tree !== 'object' || !('props' in tree)) return [];
  const node = tree as ViewNode;
  return [node, ...nodes(node.props.children)];
}

function harness(saveNativeSkinPng = async (_png: Blob, _name: string): Promise<boolean | undefined> => undefined) {
  const calls: [string, string][] = [];
  const profileSaves: { path: string; body: string }[] = [];
  const notices: string[] = [];
  const preferences = new Map<string, string>();
  let accountRefreshes = 0;
  let cancel = async (): Promise<unknown> => ({ status: 'cleared', view_model: { summary: 'Skin change canceled.' } });
  let normalize: (body: unknown) => Promise<unknown> = async () => {
    throw new Error('Unexpected skin normalization');
  };
  let confirm: () => Promise<boolean> = async () => true;
  const transport = {
    async request(method: string, path: string, body?: unknown) {
      calls.push([method, path]);
      const url = new URL(path, 'http://skin-fixture.invalid');
      if (method === 'POST' && url.pathname === '/skins/from-profile') {
        profileSaves.push({ path, body: JSON.stringify(body) });
        return skin;
      }
      if (method === 'POST' && url.pathname === '/skins/normalize') return normalize(body);
      assert.ok(url.searchParams.get('expected_account_id'));
      assert.ok(url.searchParams.get('expected_selection_revision'));
      if (method === 'POST' && url.pathname.endsWith('/apply')) {
        assert.equal(url.searchParams.get('defer'), 'true');
        return { status: 'queued', view_model: { summary: 'Skin queued.' } };
      }
      if (method === 'POST' && url.pathname === '/skins/flush') {
        assert.ok(url.searchParams.get('expected_generation'));
        return { status: 'flushed', applied: 1, view_model: { summary: 'Skin applied.' } };
      }
      if (method === 'DELETE' && url.pathname === '/skins/pending') {
        assert.ok(url.searchParams.get('expected_generation'));
        return cancel();
      }
      if (method === 'POST' && (url.pathname === '/skin/profile/reset' || url.pathname === '/skin/cape/reset')) {
        return { status: 'reset', profile_updated: true, view_model: { summary: 'Profile reset.' } };
      }
      throw new Error(`Unexpected skin request: ${method} ${path}`);
    },
    isApiError: () => false,
    apiResourceUrl: (path: string) => path,
  };
  const defaults = { DEFAULT_SKINS: [{ id: 'steve', name: 'Steve', variant: 'classic', src: 'fixture.png' }] };
  const api = apiModule<typeof import('../src/accounts/api')>('accounts/api.ts', transport.request);
  const machine = loadSource<typeof import('../src/accounts/wardrobe-state')>('accounts/wardrobe-state.ts', {
    'accounts/default-skins': defaults,
    'accounts/api': { ...api, fetchSavedSkinPng: async () => new Blob(['png']) },
    'platform/native': { saveNativeSkinPng },
    'app/toast': { toast: (message: string) => notices.push(message) },
    'ui/Dialog': { showConfirm: () => confirm() },
    'accounts/state': {
      refreshAccountsData: async () => {
        accountRefreshes += 1;
      },
    },
    'accounts/player-skin': {
      FALLBACK_SKIN_ACCOUNT_KEY: 'account:fallback',
      launcherSkinAccountKey: (id: string) => `account:${id.trim()}`,
      hasSelectedSkinForAccount: (key: string) => preferences.has(key),
      selectedSkinForAccount: (key: string) => preferences.get(key) ?? 'default:steve',
      setSelectedSkin: (value: string, key: string) => preferences.set(key, value),
      resetSelectedSkin: (key: string) => preferences.delete(key),
      refreshAccountSkin() {},
    },
  });
  const primitives = Object.fromEntries(
    ['CapePicker', 'SkinEditDialog', 'SkinFinder', 'SkinSnapshotImg', 'SkinStage', 'SkinUploadDialog', 'WearTile'].map(
      (name) => [`accounts/${name}`, { [name]: name }],
    ),
  );
  primitives['accounts/WearTile'] = { WearTile: 'WearTile', WearGrid: 'WearGrid' };
  const { Wardrobe } = loadSource<typeof import('../src/accounts/Wardrobe')>('accounts/Wardrobe.tsx', {
    ...primitives,
    'accounts/default-skins': defaults,
    'accounts/wardrobe-state': machine,
    'accounts/player-skin': { profileCape: () => null },
    'ui/Atoms': { Notice: 'Notice', Status: 'Status' },
    'ui/Icons': { Icon: 'Icon' },
    'accounts/api': api,
    'accounts/types': { NO_CAPE_VALUE: '__none' },
    'accounts/skin-menu': { savedSkinMenuItems: () => [] },
    'accounts/use-palette-fit': { usePaletteFit: () => [Infinity, Infinity] },
    'accounts/use-saved-skin-edit-workflow': { useSavedSkinEditWorkflow: () => ({ editReplacementDrop: {} }) },
    'accounts/use-saved-skin-lookup-workflow': { useSavedSkinLookupWorkflow: () => ({}) },
    'accounts/use-saved-skin-upload-workflow': { useSavedSkinUploadWorkflow: () => ({ uploadDrop: {} }) },
    'accounts/use-saved-skin-native-drag-drop': { useSavedSkinNativeDragDrop() {} },
    'preact/hooks': { useRef: <V>(value: V) => ({ current: value }), useMemo: <V>(read: () => V) => read() },
    'preact/jsx-runtime': {
      jsx: (type: unknown, props: Record<string, unknown>) => ({ type, props }),
      jsxs: (type: unknown, props: Record<string, unknown>) => ({ type, props }),
      Fragment: 'Fragment',
    },
  });
  let skins: SavedSkinsResponse = { account_id: accountA, skins: [skin], pending: null };
  // As the accounts page does whenever the account or its saved skins are other ones.
  const look = (next = machine.wardrobeContext.value): Promise<void> => {
    machine.setWardrobeContext(next);
    return settle();
  };
  return {
    machine,
    api,
    calls,
    profileSaves,
    notices,
    receive(next: Partial<SavedSkinsResponse>): Promise<void> {
      skins = { ...skins, ...next };
      machine.receiveSkins(skins);
      return look();
    },
    async wear(next = context(), change: Partial<SavedSkinsResponse> = {}): Promise<void> {
      await look(next);
      await this.receive({ account_id: next.accountKey.slice('account:'.length), ...change });
    },
    setCancel(answer: typeof cancel) {
      cancel = answer;
    },
    setNormalize(read: (body: unknown) => Promise<unknown>) {
      normalize = read;
    },
    setConfirm(read: () => Promise<boolean>) {
      confirm = read;
    },
    get accountRefreshes() {
      return accountRefreshes;
    },
    view() {
      return nodes(Wardrobe());
    },
  };
}

function inlineErrors(h: ReturnType<typeof harness>): unknown[] {
  return h
    .view()
    .filter((node) => node.type === 'Notice' && node.props.tone === 'err')
    .map((node) => (node.props.children as ViewNode).props.children);
}

function nativeSkinBoundary(invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown>) {
  const globals = { window: { __TAURI__: { core: { invoke } } }, File };
  return loadSource<typeof import('../src/platform/native')>('platform/native.ts', {}, globals);
}

test('native picker validation failures reach the upload hook and wardrobe notice unchanged', async () => {
  for (const message of ['Choose a valid PNG skin file.', 'Skin file is too large; choose a PNG under 256 KiB.']) {
    const h = harness();
    const commands: string[] = [];
    const native = nativeSkinBoundary(async (command) => {
      commands.push(command);
      throw message;
    });
    const hooks = {
      useEffect() {},
      useRef: <V>(value: V) => ({ current: value }),
      useState: <V>(value: V) => [value, () => {}],
    };
    const { useSavedSkinUploadWorkflow } = loadSource<typeof import('../src/accounts/use-saved-skin-upload-workflow')>(
      'accounts/use-saved-skin-upload-workflow.ts',
      {
        'accounts/wardrobe-state': h.machine,
        'accounts/api': h.api,
        'accounts/types': { NO_CAPE_VALUE: '__none' },
        'accounts/use-png-drop': { usePngDrop: () => ({}) },
        'accounts/use-staged-skin-png': loadSource('accounts/use-staged-skin-png.ts', {
          'platform/native': native,
          'accounts/wardrobe-state': h.machine,
          'accounts/api': h.api,
          'preact/hooks': hooks,
        }),
        'preact/hooks': hooks,
      },
    );
    let browserPickerOpened = false;
    const workflow = useSavedSkinUploadWorkflow();
    workflow.fileInputRef.current = {
      value: '',
      click() {
        browserPickerOpened = true;
      },
    } as HTMLInputElement;
    workflow.openUploadPicker();
    await settle();
    assert.deepEqual(inlineErrors(h), [message]);
    assert.deepEqual(commands, ['pick_skin_file']);
    assert.equal(browserPickerOpened, false);
    assert.deepEqual(h.calls, []);
  }
});

/** Keeps hook state across renders so a workflow observes its own earlier updates; effects mount once. */
function hookRuntime() {
  const slots: unknown[] = [];
  const mountEffects: (() => void | (() => void))[] = [];
  const cleanups: (() => void)[] = [];
  let cursor = 0;
  let mounted = false;
  let writes = 0;
  const hooks = {
    useRef<V>(initial: V) {
      const index = cursor++;
      if (!(index in slots)) slots[index] = { current: initial };
      return slots[index] as { current: V };
    },
    useState<V>(initial: V): [V, (next: V | ((current: V) => V)) => void] {
      const index = cursor++;
      if (!(index in slots)) slots[index] = initial;
      return [
        slots[index] as V,
        (next) => {
          writes += 1;
          slots[index] = typeof next === 'function' ? (next as (current: V) => V)(slots[index] as V) : next;
        },
      ];
    },
    useEffect(run: () => void | (() => void), dependencies: unknown[]) {
      cursor++;
      assert.equal(dependencies.length, 0, 'Staged skin PNG effects run once per mount');
      if (!mounted) mountEffects.push(run);
    },
  };
  return {
    hooks,
    render<T>(hook: () => T): T {
      cursor = 0;
      const result = hook();
      if (!mounted) {
        mounted = true;
        for (const run of mountEffects.splice(0)) {
          const cleanup = run();
          if (cleanup) cleanups.push(cleanup);
        }
      }
      return result;
    },
    unmount() {
      for (const cleanup of cleanups.splice(0)) cleanup();
    },
    get writes() {
      return writes;
    },
  };
}

/** The production staging owner over the harness transport, with each normalization answered by the test. */
function stagedSkinPngFixture(h: ReturnType<typeof harness>) {
  const runtime = hookRuntime();
  const revoked: string[] = [];
  const normalizations = new Map<string, ReturnType<typeof deferred<unknown>>>();
  h.setNormalize((body) => {
    const request = deferred<unknown>();
    normalizations.set((body as File).name, request);
    return request.promise;
  });
  const staged = loadSource<typeof import('../src/accounts/use-staged-skin-png')>(
    'accounts/use-staged-skin-png.ts',
    {
      'platform/native': { pickNativeSkinFile: async () => null },
      'accounts/wardrobe-state': h.machine,
      'accounts/api': h.api,
      'preact/hooks': runtime.hooks,
    },
    {
      URL: {
        createObjectURL: (file: File) => `blob:${file.name}`,
        revokeObjectURL: (url: string) => revoked.push(url),
      },
    },
  );
  const stubs = {
    'accounts/wardrobe-state': h.machine,
    'accounts/api': h.api,
    'accounts/types': { NO_CAPE_VALUE: '__none' },
    'accounts/use-png-drop': { usePngDrop: () => ({}) },
    'accounts/use-staged-skin-png': staged,
    'preact/hooks': runtime.hooks,
  };
  return {
    runtime,
    revoked,
    stubs,
    png: (name: string) => new File([new Uint8Array([137, 80, 78, 71])], name, { type: 'image/png' }),
    async answer(name: string, outcome: { variant: 'classic' | 'slim' } | { error: string }) {
      const request = normalizations.get(name);
      assert.ok(request, `${name} was sent for normalization`);
      request.resolve(
        'error' in outcome
          ? Promise.reject(new Error(outcome.error))
          : {
              texture_key: 'f'.repeat(64),
              variant_suggestion: outcome.variant,
              normalized_data_url: `data:image/png;base64,${name}`,
            },
      );
      await settle();
    },
  };
}

test('a staged upload keeps only its latest PNG, revokes each preview once and ignores late validation', async () => {
  const h = harness();
  await h.wear();
  const f = stagedSkinPngFixture(h);
  const { useSavedSkinUploadWorkflow } = loadSource<typeof import('../src/accounts/use-saved-skin-upload-workflow')>(
    'accounts/use-saved-skin-upload-workflow.ts',
    f.stubs,
  );
  const render = () => f.runtime.render(useSavedSkinUploadWorkflow);
  const input = { value: 'chosen.png' } as HTMLInputElement;
  render().fileInputRef.current = input;

  render().stageUploadFile(new File(['text'], 'notes.txt', { type: 'text/plain' }));
  assert.equal(render().stagedUpload, null);
  assert.equal(input.value, '');
  assert.deepEqual(inlineErrors(h), ['Upload a PNG skin file.']);

  render().stageUploadFile(f.png('first.png'));
  render().setStagedCapeId('cape-a');
  render().stageUploadFile(f.png('second.png'));
  assert.deepEqual(inlineErrors(h), []);
  assert.deepEqual(f.revoked, ['blob:first.png']);
  assert.equal(render().stagedCapeId, '__none');
  await f.answer('first.png', { variant: 'slim' });
  assert.equal(render().stagedUpload?.objectUrl, 'blob:second.png');
  assert.equal(render().stagedUpload?.normalizeStatus, 'checking');
  assert.equal(render().stagedCanSave, false);

  await f.answer('second.png', { variant: 'slim' });
  const ready = render();
  assert.equal(ready.stagedUpload?.normalizeStatus, 'ready');
  assert.equal(ready.stagedUpload?.normalizedDataUrl, 'data:image/png;base64,second.png');
  assert.equal(ready.stagedVariant, 'slim');
  assert.equal(ready.stagedCanSave, true);
  ready.setUploadVariant('classic');
  assert.equal(render().stagedVariant, 'classic');

  render().stageUploadFile(f.png('third.png'));
  input.value = 'third.png';
  render().clearStagedUpload();
  assert.equal(input.value, '');
  await f.answer('third.png', { error: 'Skin PNG must be 64x64.' });
  assert.equal(render().stagedUpload, null);

  render().stageUploadFile(f.png('fourth.png'));
  await f.answer('fourth.png', { error: 'Skin PNG must be 64x64.' });
  assert.equal(render().stagedUpload?.normalizeError, 'Skin PNG must be 64x64.');
  assert.equal(render().stagedCanSave, false);

  render().stageUploadFile(f.png('fifth.png'));
  f.runtime.unmount();
  const writes = f.runtime.writes;
  await f.answer('fifth.png', { error: 'Skin PNG must be 64x64.' });
  assert.equal(f.runtime.writes, writes);
  assert.deepEqual(f.revoked, [
    'blob:first.png',
    'blob:second.png',
    'blob:third.png',
    'blob:fourth.png',
    'blob:fifth.png',
  ]);
  assert.deepEqual(
    h.calls,
    ['first', 'second', 'third', 'fourth', 'fifth'].map(() => ['POST', '/skins/normalize']),
  );
});

test('an edit replacement adopts only its current detected model and a closed edit ignores late validation', async () => {
  const h = harness();
  await h.wear();
  const f = stagedSkinPngFixture(h);
  const { useSavedSkinEditWorkflow } = loadSource<typeof import('../src/accounts/use-saved-skin-edit-workflow')>(
    'accounts/use-saved-skin-edit-workflow.ts',
    {
      ...f.stubs,
      'accounts/player-skin': { moveSavedSkin() {} },
      'app/toast': { toast() {} },
      'ui/Dialog': { showConfirm: async () => true },
    },
  );
  const render = () => f.runtime.render(useSavedSkinEditWorkflow);

  render().stageEditReplacementFile(f.png('unopened.png'));
  assert.equal(render().editReplacement, null);
  assert.deepEqual(f.revoked, []);

  assert.equal(await render().startEdit(skin), true);
  render().stageEditReplacementFile(f.png('first.png'));
  render().stageEditReplacementFile(f.png('second.png'));
  await f.answer('first.png', { variant: 'slim' });
  assert.equal(render().editVariant, 'classic');
  assert.equal(render().editReplacementReady, false);

  await f.answer('second.png', { variant: 'slim' });
  const ready = render();
  assert.equal(ready.editVariant, 'slim');
  assert.equal(ready.editReplacementReady, true);
  assert.equal(ready.editReplacement?.normalizedDataUrl, 'data:image/png;base64,second.png');
  ready.setEditVariant('classic');
  assert.equal(render().editVariant, 'classic');
  assert.equal(render().savedSkinEditHasChanges(skin), true);

  render().clearEditReplacement();
  assert.equal(render().savedSkinEditHasChanges(skin), false);

  render().stageEditReplacementFile(f.png('third.png'));
  render().cancelEdit();
  await f.answer('third.png', { variant: 'slim' });
  const closed = render();
  assert.equal(closed.editKey, null);
  assert.equal(closed.editReplacement, null);
  assert.equal(closed.editVariant, 'classic');
  assert.deepEqual(f.revoked, ['blob:first.png', 'blob:second.png', 'blob:third.png']);
});

test('unexpected native skin rejection shapes use safe copy and later file reads still succeed', async () => {
  let reject = true;
  let reason: unknown;
  const native = nativeSkinBoundary(async () => {
    if (reject) throw reason;
    return { name: 'admitted.png', bytes: [137, 80, 78, 71] };
  });
  for (reason of [
    '',
    '  ',
    new Error('private transport detail'),
    {
      message: 'private transport detail',
      toString() {
        throw new Error('unexpected coercion');
      },
    },
    null,
  ]) {
    await assert.rejects(native.pickNativeSkinFile(), (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.equal(error.message, 'Could not read skin file.');
      return true;
    });
  }
  reject = false;
  const file = await native.pickNativeSkinFile();
  assert.ok(file instanceof File);
  assert.equal(file.name, 'admitted.png');
  assert.deepEqual([...new Uint8Array(await file.arrayBuffer())], [137, 80, 78, 71]);
  assert.equal(await nativeSkinBoundary(async () => null).pickNativeSkinFile(), null);
});

const queuedTiles = (h: ReturnType<typeof harness>): number =>
  h.view().filter((node) => node.type === 'WearTile' && node.props.queued === true).length;

test('an applied skin waits in the wardrobe until it has settled, and then says why it failed', async () => {
  const h = harness();
  await h.wear();
  await h.machine.applySkin(skin.texture_key);
  assert.deepEqual(h.notices, ['Skin queued.']);
  await h.receive({ pending: pending() });
  assert.equal(queuedTiles(h), 1);
  assert.deepEqual(inlineErrors(h), []);
  await h.receive({ pending: pending({ error: 'Minecraft is temporarily unavailable.' }) });
  assert.equal(queuedTiles(h), 1);
  assert.deepEqual(inlineErrors(h), ['Minecraft is temporarily unavailable.']);
  assert.equal(h.accountRefreshes, 0);
  await h.receive({ pending: pending({ phase: 'failed', error: failure }) });
  assert.equal(queuedTiles(h), 0);
  assert.deepEqual(inlineErrors(h), [failure]);
  assert.equal(h.accountRefreshes, 1, 'the Minecraft profile may be another one now');
  assert.equal(h.calls.length, 1);
});

test('the wardrobe shows only the queue of the account it is open for', async () => {
  const h = harness();
  await h.wear(context(), { pending: pending({ error: failure }) });
  h.machine.setWardrobeContext(context(accountB));
  assert.equal(h.machine.wardrobeData.value.state, 'loading');
  assert.deepEqual(inlineErrors(h), []);
  await h.receive({ account_id: accountB, pending: null });
  assert.equal(h.machine.wardrobeData.value.state, 'ready');
  assert.equal(queuedTiles(h), 0);
});

test('a late cancellation of the previous account says nothing', async () => {
  const h = harness();
  await h.wear(context(), { pending: pending() });
  const cancelled = deferred<unknown>();
  h.setCancel(() => cancelled.promise);
  const operation = h.machine.cancelPendingApply();
  await h.wear(context(accountB), { pending: pending({ account_id: accountB, generation: 2 }) });
  cancelled.resolve({ status: 'cleared', view_model: { summary: 'Skin change canceled.' } });
  await operation;
  assert.equal(h.machine.wardrobeData.value.pendingApply?.account_id, accountB);
  assert.deepEqual(h.notices, []);
});

test('skin commands bind account and selection, and queue commands bind the displayed generation', async () => {
  const h = harness();
  await h.wear();
  await h.machine.applySkin(skin.texture_key);
  await h.receive({ pending: pending() });
  await h.machine.flushPendingApply();
  await h.receive({ pending: pending({ generation: 8 }) });
  await h.machine.cancelPendingApply();
  const commands = h.calls;
  assert.equal(commands.length, 3);
  for (const [, path] of commands) {
    const params = new URL(path, 'http://skin-fixture.invalid').searchParams;
    assert.equal(params.get('expected_account_id'), accountA);
    assert.equal(params.get('expected_selection_revision'), '7');
  }
  assert.equal(new URL(commands[1][1], 'http://skin-fixture.invalid').searchParams.get('expected_generation'), '1');
  assert.equal(new URL(commands[2][1], 'http://skin-fixture.invalid').searchParams.get('expected_generation'), '8');
});

test('a changed selection revision invalidates delayed apply even when the selected account returns to A', async () => {
  const h = harness();
  await h.wear();
  const capture = h.machine.captureWardrobeContext();
  await h.wear(context(accountA, 9));
  await assert.rejects(h.machine.applySavedSkin(skin.texture_key, { capture }), /The account changed/);
  assert.equal(h.calls.length, 0);
});

test('profile reset commands bind the confirmed account and selection', async () => {
  for (const [action, route] of [
    ['resetProfileSkin', '/skin/profile/reset'],
    ['resetProfileCape', '/skin/cape/reset'],
  ] as const) {
    const h = harness();
    await h.wear(profileContext());
    h.calls.length = 0;
    await h.machine[action]();
    const commands = h.calls;
    assert.equal(commands.length, 1);
    const url = new URL(commands[0][1], 'http://skin-fixture.invalid');
    assert.equal(url.pathname, route);
    assert.equal(url.searchParams.get('expected_account_id'), accountA);
    assert.equal(url.searchParams.get('expected_selection_revision'), '7');
    assert.equal(h.machine.wardrobeNotice.value, null);
  }
});

test('automatic seeding and manual profile save serialize the displayed account and selection with the profile options', async () => {
  const h = harness();
  await h.wear(profileContext());
  const assertSaved = (label: string): void => {
    assert.equal(h.profileSaves.length, 1, label);
    const { path, body } = h.profileSaves[0];
    const url = new URL(path, 'http://skin-fixture.invalid');
    assert.equal(url.pathname, '/skins/from-profile', label);
    assert.equal(url.searchParams.get('expected_account_id'), accountA, label);
    assert.equal(url.searchParams.get('expected_selection_revision'), '7', label);
    assert.deepEqual(JSON.parse(body), { mark_current: true }, label);
  };
  assertSaved('automatic');
  h.profileSaves.length = 0;
  await h.machine.saveProfileSkinLocally();
  assertSaved('manual');
});

test('onboarding keeps an existing offline look until the player explicitly chooses another', async () => {
  const account = { account_id: accountA, kind: 'offline', display_name: 'Juniper' };
  const changes: string[][] = [];
  const { finishOnboarding } = loadSource<typeof import('../src/onboarding/finish')>('onboarding/finish.ts', {
    'accounts/default-skins': { DEFAULT_SKINS: [{ id: 'steve' }] },
    'accounts/state': {
      accountsSnapshot: { value: { state: 'ready', accounts: [account] } },
      refreshAccountsData: async () => {},
      selectAccount: async (target: unknown) => target === account,
      activeAccount: () => account,
    },
    'accounts/player-skin': {
      launcherSkinAccountKey: (id: string) => `account:${id}`,
      setSelectedSkin: (...args: string[]) => changes.push(args),
    },
    'accounts/api': {},
    'app/local-state': { flushLocalState: async () => {} },
    'app/store': { offers: { value: { discord: true, telemetry: true } } },
    'settings/autosave': { saveConfigPatch: async () => {} },
    'settings/state': { config: { value: null } },
    'music/music': { Music: { applyConfig() {} } },
  });
  const look = { id: 'alex', name: 'Alex', src: 'skins/alex.png' };
  const preferences = { music: false, discord: true, telemetry: false };
  const choice = { kind: 'offline', name: account.display_name, look } as const;
  await finishOnboarding({ ...choice, lookChosen: false }, preferences);
  assert.equal(changes.length, 0);
  await finishOnboarding({ ...choice, lookChosen: true }, preferences);
  assert.deepEqual(changes, [['default:alex', `account:${accountA}`]]);
});

for (const missingTarget of [false, true]) {
  test(`onboarding profile seed ${missingTarget ? 'skips a missing target and completes' : 'keeps its pre-save selection while config is pending'}`, async () => {
    const savedPreferences = deferred<void>();
    const savedConfig = deferred<void>();
    const calls: { method: string; path: string; body: string }[] = [];
    const accountsSnapshot = {
      value: {
        state: 'ready',
        accounts: missingTarget ? [] : [{ account_id: accountA, kind: 'microsoft', active: true }],
        selection_revision: missingTarget ? null : Number.MAX_SAFE_INTEGER,
      },
    };
    const patches: unknown[] = [];
    const call = async (method: string, path: string, body?: unknown) => {
      calls.push({ method, path, body: JSON.stringify(body) });
      throw new Error('Stale fixture selection');
    };
    const { finishOnboarding } = loadSource<typeof import('../src/onboarding/finish')>(
      'onboarding/finish.ts',
      {
        'app/local-state': { flushLocalState: () => savedPreferences.promise },
        'app/store': { offers: { value: { discord: true, telemetry: true } } },
        'accounts/default-skins': { DEFAULT_SKINS: [{ id: 'steve' }] },
        'settings/autosave': {
          saveConfigPatch: (patch: unknown) => {
            patches.push(structuredClone(patch));
            return savedConfig.promise;
          },
        },
        'accounts/state': { accountsSnapshot },
        'music/music': { Music: { applyConfig() {} } },
        'accounts/player-skin': { refreshAccountSkin() {} },
        'settings/state': { config: { value: null } },
        'accounts/api': apiModule('accounts/api.ts', call),
      },
      { console: { warn() {} } },
    );
    const finished = finishOnboarding({ kind: 'microsoft' }, { music: false, discord: false, telemetry: false });
    assert.equal(patches.length, 0);
    savedPreferences.resolve();
    await settle();
    assert.equal(patches.length, 1);
    assert.equal(calls.length, 0);
    accountsSnapshot.value = {
      ...accountsSnapshot.value,
      accounts: [{ account_id: accountB, kind: 'microsoft', active: true }],
      selection_revision: 3,
    };
    savedConfig.resolve();
    await finished;
    const seeds = calls.filter((call) => call.path.startsWith('/skins/from-profile'));
    assert.equal(seeds.length, missingTarget ? 0 : 1);
    if (!missingTarget) {
      const url = new URL(seeds[0].path, 'http://skin-fixture.invalid');
      assert.equal(url.searchParams.get('expected_account_id'), accountA);
      assert.equal(url.searchParams.get('expected_selection_revision'), String(Number.MAX_SAFE_INTEGER));
      assert.deepEqual(JSON.parse(seeds[0].body), { mark_current: true });
    }
    assert.deepEqual(patches, [
      {
        onboarding_done: true,
        music_enabled: false,
        music_volume: 5,
        telemetry_enabled: false,
        discord_rpc_enabled: false,
        discord_rpc_onboarding_seen: true,
      },
    ]);
  });
}

test('cancelled or stale profile reset confirmations never send a reset', async () => {
  for (const action of ['resetProfileSkin', 'resetProfileCape'] as const) {
    for (const outcome of ['cancel', 'switch', 'reselect'] as const) {
      const h = harness();
      await h.wear(profileContext());
      h.calls.length = 0;
      const confirmation = deferred<boolean>();
      h.setConfirm(() => confirmation.promise);
      const resetting = h.machine[action]();
      if (outcome !== 'cancel') h.machine.setWardrobeContext(context(accountB, 8));
      if (outcome === 'reselect') h.machine.setWardrobeContext(profileContext(9));
      confirmation.resolve(outcome !== 'cancel');
      await resetting;
      assert.equal(h.calls.filter(([method, path]) => method === 'POST' && path.startsWith('/skin/')).length, 0);
    }
  }
});

test('missing selection or pending generation refuses commands with a visible actionable error', async () => {
  const h = harness();
  await h.wear(context(accountA, null));
  await h.machine.applySkin(skin.texture_key);
  assert.deepEqual(inlineErrors(h), ['Refresh the selected account before changing its skin.']);
  await h.wear();
  await h.machine.cancelPendingApply();
  assert.deepEqual(inlineErrors(h), ['Refresh the queued skin change before trying again.']);
  assert.equal(h.calls.length, 0);
});

test('Download PNG says how saving ended', async () => {
  const saved = harness(async (png, name) => {
    assert.equal(await png.text(), 'png');
    return name === `${skin.name}.png`;
  });
  await saved.machine.downloadSavedSkin(skin);
  assert.deepEqual(saved.notices, ['Skin PNG downloaded']);

  const dismissed = harness(async () => false);
  await dismissed.machine.downloadSavedSkin(skin);
  assert.deepEqual(dismissed.notices, []);
  assert.equal(dismissed.machine.wardrobeNotice.value, null);

  const refused = harness(async () => {
    throw new Error('The skin PNG destination is full. Free space and try again.');
  });
  await refused.machine.downloadSavedSkin(skin);
  assert.deepEqual(refused.notices, []);
  assert.match(refused.machine.wardrobeNotice.value ?? '', /destination is full/);
});
