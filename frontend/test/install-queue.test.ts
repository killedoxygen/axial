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
    ['Row', 'FailureRow', 'RetryInstall', 'Lead', 'Target'].includes(node.type.name)
  )
    return nodes(node.type(node.props));
  return [node, ...nodes(node.props.children)];
}

function installing(overrides: Partial<InstallQueueActiveViewModel> = {}): InstallQueueActiveViewModel {
  return {
    queue_id: 'queue-active',
    install_id: 'install-active',
    operation_id: 'operation-active',
    kind: 'loader',
    title: 'Quilt',
    label: 'Quilt 0.29.1 for Minecraft 1.20.1',
    summary: 'Preparing loader',
    install_item: {
      version_id: 'opaque-installed-version',
      loader: {
        component_id: 'org.quiltmc.quilt-loader',
        build_id: 'opaque-build',
        minecraft_version: '1.20.1',
        loader_version: '0.29.1',
      },
    },
    progress: {
      phase_id: 'processors',
      label: 'Preparing loader',
      progress_pct: 70,
      terminal: false,
      failed: false,
    },
    ...overrides,
  };
}

function queue(active: InstallQueueActiveViewModel | null = installing(), revision = 1): InstallQueueStateResponse {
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
      'ui/Atoms': atoms,
      'install/queue': machine,
    }),
    'instances/state': store,
  });
  return {
    machine,
    notices,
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
  };
}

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
      h.machine.handleInstallClick({ version_id: '1.20.1' });
      await flush();
      h.emit({
        ...queue(installing({ install_id: 'next-install', queue_id: 'next-queue' }), restart ? 1 : 3),
        queue_epoch: restart ? 'restarted-process' : 'current-process',
        registry_revision: 1,
      });
      await flush();
      const reads = h.calls.filter((call) => call.path === '/instances').length;
      oldReply.resolve({ ...queue(null, 2), registry_revision: 0 });
      await flush();
      assert.equal(h.machine.activeDownload.value?.queueId, 'next-queue');
      assert.deepEqual(h.machine.downloadFailures.value, []);
      assert.equal(h.calls.filter((call) => call.path === '/instances').length, reads);
      assert.equal(h.calls.filter((call) => call.method === 'POST').length, 1);
    }
  });
}

test('Retry and removal keep their exact items', async () => {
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
  const failureView = h.view();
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
