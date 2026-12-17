import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, loadSource, requireDependency } from './source';
import * as installItems from '../src/install/item';
import * as downloadPresenters from '../src/install/presenters';
import type { InstallQueueActiveViewModel } from '../src/generated/InstallQueueActiveViewModel';
import type { InstallQueueStateResponse } from '../src/generated/InstallQueueStateResponse';

const jsx = requireDependency('preact/jsx-runtime');
const signals: typeof import('@preact/signals') = requireDependency('@preact/signals');

const { signal } = signals;
function deferred<T>() {
  let resolveValue!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((done, fail) => {
    resolveValue = done;
    reject = fail;
  });
  return { promise, resolve: resolveValue, reject };
}
const flush = (): Promise<void> => new Promise((done) => setImmediate(done));
type Node = { type: unknown; props: Record<string, unknown> };
function nodes(value: unknown): Node[] {
  if (Array.isArray(value)) return value.flatMap(nodes);
  if (!value || typeof value !== 'object' || !('props' in value)) return [];
  const node = value as Node;
  if (
    typeof node.type === 'function' &&
    ['Row', 'FailureRow', 'InstallRecovery', 'Lead', 'Target'].includes(node.type.name)
  )
    return nodes(node.type(node.props));
  return [node, ...nodes(node.props.children)];
}

function retained(overrides: Partial<InstallQueueActiveViewModel> = {}): InstallQueueActiveViewModel {
  return {
    queue_id: 'queue-retained',
    install_id: 'install-retained',
    operation_id: 'operation-retained',
    kind: 'loader',
    title: 'Quilt',
    label: 'Quilt 0.29.1 for Minecraft 1.20.1',
    summary: 'Settlement pending',
    install_item: {
      version_id: 'opaque-installed-version',
      loader: {
        component_id: 'org.quiltmc.quilt-loader',
        build_id: 'opaque-retained-build',
        minecraft_version: '1.20.1',
        loader_version: '0.29.1',
      },
    },
    progress: {
      phase_id: 'settlement_pending',
      label: 'Settlement pending',
      progress_pct: 70,
      terminal: false,
      failed: false,
    },
    retry_action: { action: 'retry', label: 'Retry settlement', enabled: true },
    ...overrides,
  };
}

function queue(active: InstallQueueActiveViewModel | null = retained(), revision = 1): InstallQueueStateResponse {
  return {
    queue_epoch: 'current-process',
    revision,
    registry_revision: 0,
    failures: [],
    ...(active ? { active } : {}),
    items: [],
    view_model: {
      state_id: active ? 'active' : 'idle',
      status_label: active ? 'Installing' : 'Idle',
      title: 'Downloads',
      summary: '',
      queued_count: 0,
      queued_count_label: 'No queued downloads',
      queued_item_label: 'No items queued',
      section_title: 'Queue',
      empty_title: 'Nothing downloading',
      empty_summary: '',
    },
  };
}

function harness() {
  const calls: Array<{ method: string; path: string; body?: unknown }> = [];
  const errors: string[] = [];
  let subscriptions = 0;
  let receive: ((value: InstallQueueStateResponse) => void) | undefined;
  let request: (method: string, path: string) => Promise<unknown> = async () => queue(null, 2);
  const store = {
    versions: signal<unknown[]>([]),
    instances: signal<unknown[]>([]),
    lastInstanceId: signal(null),
    config: signal(null),
    launchSessions: signal({}),
    launchState: signal({ status: 'idle' }),
  };
  const call = async (method: string, path: string, body?: unknown) => {
    calls.push({ method, path, body });
    if (path === '/versions') return { versions: [] };
    if (path === '/instances') return { instances: [], last_instance_id: null };
    return request(method, path);
  };
  const subscribe = (
    _path: string,
    options: { onValue(value: unknown, event: string, revision: number | null): void },
  ) => {
    receive = (value) => options.onValue(value, 'message', value.revision);
    subscriptions++;
    return () => {};
  };
  const notices: unknown[][] = [];
  const toast = {
    errMessage: String,
    showError: (message: string) => errors.push(message),
    toast: (...args: unknown[]) => notices.push(args),
  };
  const machine = loadSource<typeof import('../src/install/queue')>('install/queue.ts', {
    '@preact/signals': signals,
    'app/toast': toast,
    'install/api': apiModule('install/api.ts', call, subscribe),
    'instances/api': apiModule('instances/api.ts', call),
    'settings/state': store,
    'instances/state': store,
    'launch/state': store,
    'content/activity': { markContentChanged() {} },
    'install/item': installItems,
    'install/presenters': downloadPresenters,
  });
  const atoms = loadSource<typeof import('../src/ui/Atoms')>('ui/Atoms.tsx', {
    'preact/jsx-runtime': jsx,
    'ui/Icons': { Icon: 'Icon' },
    'ui/Face': { Face: 'Face' },
    'ui/motion': { glideThumb() {}, settleWidth() {} },
  });
  const commands: string[] = [];
  const native = loadSource(
    'platform/native.ts',
    {},
    {
      window: { __TAURI__: { core: { invoke: async (name: string) => commands.push(name) } } },
    },
  );
  const view = loadSource<typeof import('../src/install/DownloadsView')>('install/DownloadsView.tsx', {
    'preact/jsx-runtime': jsx,
    'ui/Atoms': atoms,
    'ui/Icons': { Icon: 'Icon' },
    'ui/Face': { Face: 'Face' },
    'ui/InstanceVisual': { InstanceTile: 'InstanceTile' },
    'app/route': { navigate() {}, openCreate() {} },
    'discover/shared': { KIND_ICON: {} },
    'create/defaults': { loaderKeyFromComponentId: () => 'fabric' },
    'create/loader-logos': { LoaderLogo: 'LoaderLogo' },
    'ui/use-now': { useNowTicker: () => 0 },
    'install/queue': machine,
    'install/DownloadFailureNotice': loadSource('install/DownloadFailureNotice.tsx', {
      'preact/jsx-runtime': jsx,
      'preact/hooks': { useState: () => [undefined, () => {}], useEffect() {} },
      'ui/Atoms': atoms,
      'install/queue': machine,
      'ui/Modal': { Modal: 'Modal', ModalContent: 'ModalContent', ModalTitle: 'ModalTitle' },
      'platform/native': native,
    }),
    'instances/state': store,
  });
  return {
    machine,
    notices,
    commands,
    calls,
    errors,
    store,
    get subscriptions() {
      return subscriptions;
    },
    request(next: typeof request) {
      request = next;
    },
    load(value: InstallQueueStateResponse) {
      return machine.applyInstallQueueResponse(value, { connectActive: true });
    },
    emit(value: InstallQueueStateResponse) {
      assert.ok(receive);
      receive(value);
    },
    view() {
      return nodes(view.DownloadsView());
    },
    retryButton(): Node | undefined {
      const button = nodes(view.DownloadsView()).find(
        (node) => node.type === atoms.Button && node.props.children === 'Retry settlement',
      );
      return button ? (atoms.Button(button.props) as Node) : undefined;
    },
  };
}

test('Downloads only exposes the backend retry action with an exact install identity', async () => {
  const h = harness();
  const omitted = retained();
  delete omitted.retry_action;
  for (const [index, active] of [
    omitted,
    retained({ retry_action: { action: 'cancel', label: 'Cancel', enabled: true } }),
    retained({ install_id: undefined }),
  ].entries()) {
    await h.load(queue(active, index + 1));
    assert.equal(h.retryButton(), undefined);
    await h.machine.retryActiveInstall('install-retained');
  }
  assert.equal(h.calls.filter((call) => call.method === 'POST').length, 0);
  await h.load(
    queue(
      retained({
        retry_action: {
          action: 'retry',
          label: 'Retry settlement',
          enabled: false,
          disabled_reason: 'Settlement in progress',
        },
      }),
      10,
    ),
  );
  const disabled = h.retryButton();
  assert.ok(disabled);
  assert.equal(disabled.props.disabled, true);
  assert.equal(disabled.props.title, 'Settlement in progress');
  assert.equal(disabled.props.onClick, undefined);
  await h.machine.retryActiveInstall('install-retained');
  assert.equal(h.calls.filter((call) => call.method === 'POST').length, 0);
});

for (const kind of ['vanilla', 'loader'] as const) {
  test(`${kind} retained retry pins its install identity and existing queue request while pending`, async () => {
    const h = harness();
    const active = retained({
      kind,
      install_id: 'exact/install?identity',
      ...(kind === 'vanilla' ? { install_item: { version_id: '1.20.1' } } : {}),
    });
    await h.load(queue(active));
    const reply = deferred<unknown>();
    h.request(() => reply.promise);
    const button = h.retryButton();
    assert.ok(button);
    assert.equal(button.props.class, 'cp-btn cp-btn--sm cp-btn--secondary');
    assert.equal(nodes(button).find((node) => node.type === 'span')?.props.children, 'Retry settlement');
    (button.props.onClick as () => void)();
    await h.machine.retryActiveInstall(active.install_id!);
    assert.equal(h.machine.activeInstallRetryPending.value, true);
    assert.equal(h.retryButton()?.props.disabled, true);
    const posts = h.calls.filter((call) => call.method === 'POST');
    assert.equal(posts.length, 1);
    assert.equal(posts[0].path, '/install/queue/retry?expected_install_id=exact%2Finstall%3Fidentity');
    assert.deepEqual(
      posts[0].body,
      kind === 'loader'
        ? { kind: 'loader', component_id: 'org.quiltmc.quilt-loader', build_id: 'opaque-retained-build' }
        : { kind: 'vanilla', version_id: '1.20.1' },
    );
    reply.resolve(queue(null, 2));
    await flush();
    assert.equal(h.machine.activeInstallRetryPending.value, false);
    assert.equal(h.machine.activeDownload.value, null);
    assert.equal(h.calls.filter((call) => call.path === '/install/queue').length, 0);
  });
}

test('a stale rendered retry cannot target the next active install', async () => {
  const h = harness();
  await h.load(queue());
  const oldButton = h.retryButton();
  assert.ok(oldButton);
  await h.load(queue(retained({ install_id: 'next-install', queue_id: 'next-queue' }), 2));
  (oldButton.props.onClick as () => void)();
  await flush();
  assert.equal(h.calls.filter((call) => call.method === 'POST').length, 0);
  assert.equal(h.machine.activeDownload.value?.installId, 'next-install');
});

for (const failure of ['Response lost', 'Install is busy']) {
  test(`${failure} refreshes authoritative queue state without replaying the retry`, async () => {
    const h = harness();
    await h.load(queue());
    const read = deferred<unknown>();
    h.request(async (method) => {
      if (method === 'POST') throw new Error(failure);
      return read.promise;
    });
    const retry = h.machine.retryActiveInstall('install-retained');
    await flush();
    await h.machine.retryActiveInstall('install-retained');
    assert.equal(h.machine.activeInstallRetryPending.value, true);
    assert.equal(h.machine.activeDownload.value?.installId, 'install-retained');
    assert.deepEqual(h.machine.downloadFailures.value, []);
    assert.equal(h.calls.filter((call) => call.method === 'POST').length, 1);
    assert.equal(h.calls.filter((call) => call.path === '/install/queue').length, 1);
    read.resolve(
      queue(
        retained({
          retry_action: {
            action: 'retry',
            label: 'Retry settlement',
            enabled: false,
            disabled_reason: 'Settlement in progress',
          },
        }),
        2,
      ),
    );
    await retry;
    assert.equal(h.machine.activeInstallRetryPending.value, false);
    assert.equal(h.retryButton()?.props.disabled, true);
    assert.deepEqual(h.machine.downloadFailures.value, []);
    assert.equal(h.errors.length, 1);
    assert.equal(h.subscriptions, 1);
  });
}

test('failed mutation and reconciliation reads preserve the active install until its stream settles it', async () => {
  const h = harness();
  await h.load(queue());
  h.request(async () => {
    throw new Error('Connection unavailable');
  });
  await h.machine.retryActiveInstall('install-retained');
  assert.equal(h.machine.activeDownload.value?.installId, 'install-retained');
  assert.deepEqual(h.machine.downloadFailures.value, []);
  assert.equal(h.calls.filter((call) => call.method === 'POST').length, 1);
  assert.equal(h.calls.filter((call) => call.path === '/install/queue').length, 1);
  const settled = { ...queue(null, 3), registry_revision: 1 };
  h.emit(settled);
  await flush();
  assert.equal(h.machine.activeDownload.value, null);
  assert.equal(h.calls.filter((call) => call.path === '/instances').length, 2);
  assert.equal(h.calls.filter((call) => call.path === '/versions').length, 2);
  assert.equal(h.calls.filter((call) => call.method === 'POST').length, 1);
});

for (const delivery of ['response', 'reconciliation'] as const) {
  test(`an older ${delivery} cannot replace a newer active install or registry projection`, async () => {
    for (const restart of [false, true]) {
      const h = harness();
      await h.load(queue());
      const oldReply = deferred<unknown>();
      h.request(async (method) => {
        if (delivery === 'reconciliation' && method === 'POST') throw new Error('Response lost');
        return oldReply.promise;
      });
      const retry = h.machine.retryActiveInstall('install-retained');
      await flush();
      h.emit({
        ...queue(retained({ install_id: 'next-install', queue_id: 'next-queue' }), restart ? 1 : 3),
        queue_epoch: restart ? 'restarted-process' : 'current-process',
        registry_revision: 1,
      });
      await flush();
      const reads = h.calls.filter((call) => call.path === '/instances').length;
      oldReply.resolve({ ...queue(null, 2), registry_revision: 0 });
      await retry;
      assert.equal(h.machine.activeDownload.value?.installId, 'next-install');
      assert.deepEqual(h.machine.downloadFailures.value, []);
      assert.equal(h.calls.filter((call) => call.path === '/instances').length, reads);
      assert.equal(h.calls.filter((call) => call.method === 'POST').length, 1);
    }
  });
}

test('Rosetta setup is explicit and retry and removal keep their exact items', async () => {
  const h = harness();
  const failed = queue(null);
  failed.failures = [
    {
      failed_at_ms: 1,
      queue_id: 'failed-queue',
      install_id: 'failed-install',
      operation_id: 'failed-operation',
      label: 'Minecraft',
      install_item: { version_id: '1.20.1' },
      failure_view_model: {
        state_id: 'failed',
        title: 'Install failed',
        tone: 'err',
        summary: 'Download failed',
        details: [],
        retry_action: { action: 'retry', label: 'Retry', enabled: true },
        dismiss_action: { action: 'dismiss', label: 'Dismiss', enabled: true },
      },
    },
  ];
  await h.load(failed);
  assert.equal(h.retryButton(), undefined);
  assert.ok(!h.view().some((node) => node.props.children === 'Set up Rosetta…'));
  failed.failures[0].failure_view_model.state_id = 'rosetta_required';
  await h.load({ ...failed, revision: 2 });
  const failureView = h.view();
  const setup = failureView.find((node) => node.props.children === 'Set up Rosetta…');
  assert.ok(setup);
  assert.deepEqual(h.commands, []);
  await (setup.props.onClick as () => Promise<void>)();
  assert.deepEqual(h.commands, ['open_rosetta_installer']);
  assert.ok(!h.calls.some((call) => call.method === 'POST'));
  const notice = failureView.find(
    (node) => node.props.children === 'Retry' && typeof node.props.onClick === 'function',
  );
  assert.ok(notice);
  (notice.props.onClick as () => void)();
  await flush();
  assert.deepEqual(
    h.calls.find((call) => call.method === 'POST'),
    {
      method: 'POST',
      path: '/install/queue/retry',
      body: { kind: 'vanilla', version_id: '1.20.1' },
    },
  );
  h.request(async () => queue(null, 3));
  const dismiss = failureView.find(
    (node) => node.props.children === 'Dismiss' && typeof node.props.onClick === 'function',
  );
  assert.ok(dismiss);
  await (dismiss.props.onClick as () => Promise<void>)();
  await flush();
  assert.deepEqual(
    h.calls.filter((call) => call.method === 'DELETE').map((call) => call.path),
    ['/install/queue/failures/failed-operation'],
  );
  assert.deepEqual(h.machine.downloadFailures.value, []);
  const queued = queue(null, 4);
  queued.items = [
    {
      queue_id: 'queued/id',
      state_id: 'queued',
      kind: 'vanilla',
      title: 'Minecraft',
      label: '1.20.1',
      summary: 'Queued',
      detail: '',
      position: 1,
      total: 1,
      install_item: { version_id: '1.20.1' },
      remove_action: { action: 'remove_from_queue', label: 'Remove', enabled: true },
    },
  ];
  await h.load(queued);
  h.request(async () => queue(null, 5));
  await h.machine.removeQueuedInstall('queued/id');
  assert.deepEqual(
    h.calls.filter((call) => call.method === 'DELETE').map((call) => call.path),
    ['/install/queue/failures/failed-operation', '/install/queue/queued%2Fid'],
  );
  assert.equal(h.machine.downloadQueue.value.items.length, 0);
  assert.equal(h.errors.length, 0);
});

test('a command warning survives the stream delivering the queue revision first', async () => {
  const h = harness();
  const response = queue(null);
  await h.load(response);
  const notice = {
    state_id: 'removed_cleanup_pending',
    tone: 'warn',
    message: 'Cleanup incomplete.',
    detail: 'Resume deletion.',
  } as const;
  await h.machine.applyInstallQueueResponse({ ...response, notice }, { showNotice: true });
  assert.deepEqual(structuredClone(h.notices), [['Cleanup incomplete.', 'warn', { detail: 'Resume deletion.' }]]);
  h.machine.disconnectInstallQueue();
});
