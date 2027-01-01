import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, loadSource, pageParts, requireDependency, shown } from './source';
import { queueSnapshot } from './wire';
import * as installItems from '../src/install/item';
import * as installPresenters from '../src/install/presenters';
import type { InstallProgressViewModel } from '../src/generated/InstallProgressViewModel';
import type { InstallQueueActiveViewModel } from '../src/generated/InstallQueueActiveViewModel';

const jsx = requireDependency('preact/jsx-runtime');
type Node = { type: unknown; props: Record<string, unknown> };

const loader = {
  version_id: 'loader-v2-opaque-installed-identity',
  loader: {
    component_id: 'net.fabricmc.fabric-loader',
    build_id: 'opaque-build-identity',
    minecraft_version: '1.20.1',
    loader_version: '0.19.5',
  },
} as const;
const label = 'Fabric 0.19.5 for Minecraft 1.20.1';

function active(phase: string, pct: number, overrides: Partial<InstallQueueActiveViewModel> = {}) {
  const step = { phase_id: phase, label: phase, progress_pct: pct };
  const progress: InstallProgressViewModel = {
    ...step,
    active_step: { ...step, current: 0, total: 1 },
    terminal: false,
    failed: false,
  };
  return {
    queue_id: 'active-queue',
    install_id: 'first',
    operation_id: 'first',
    kind: 'loader' as const,
    title: label,
    label,
    summary: '',
    install_item: loader,
    progress,
    ...overrides,
  };
}

function harness() {
  const calls: unknown[][] = [];
  const errors: string[] = [];
  const instances = requireDependency('@preact/signals').signal([]);
  const queue = loadSource<typeof import('../src/install/queue')>('install/queue.ts', {
    'app/habits': {},
    'app/sound': { Sound: { ui() {} } },
    'platform/native': { desktopPlatform: () => 'browser' },
    'app/toast': { errMessage: String, showError: (message: string) => errors.push(message), toast: assert.fail },
    'install/api': apiModule('install/api.ts', async (...call) => {
      calls.push(structuredClone(call.filter((part) => part !== undefined)));
      return { started_install: null, notice: null };
    }),
    'instances/state': { checkedInstalls: { value: 0 } },
    'content/activity': { markContentChanged() {} },
    'install/item': installItems,
    'install/presenters': installPresenters,
  });
  const atoms = { Button: 'Button', Empty: 'Empty', Fact: 'Fact', Meter: 'Meter', Notice: 'Notice' };
  const { DownloadsView } = loadSource<typeof import('../src/install/DownloadsView')>('install/DownloadsView.tsx', {
    'preact/jsx-runtime': jsx,
    'ui/Atoms': atoms,
    'ui/Face': { Face: 'Face' },
    'ui/Icons': { Icon: 'Icon' },
    'ui/Art': { Art: 'Art' },
    'ui/InstanceVisual': { InstanceTile: 'InstanceTile' },
    'ui/Item': { Item: 'Item' },
    'ui/Page': pageParts,
    'ui/use-now': { useNowTicker: () => 0 },
    'app/route': { navigate() {}, openCreate() {} },
    'discover/shared': { KIND_ICON: {} },
    'create/defaults': { loaderKeyFromComponentId: () => 'fabric' },
    'create/loader-logos': { LoaderLogo: 'LoaderLogo' },
    'install/queue': queue,
    'install/DownloadFailureNotice': loadSource('install/DownloadFailureNotice.tsx', {
      'preact/jsx-runtime': jsx,
      'ui/Atoms': atoms,
      'install/queue': queue,
    }),
    'instances/state': { instances },
  });
  function nodes(value: unknown): Node[] {
    if (Array.isArray(value)) return value.flatMap(nodes);
    if (!value || typeof value !== 'object' || !('props' in value)) return [];
    const node = value as Node;
    if (typeof node.type === 'function') return nodes(node.type(node.props));
    return [node, ...nodes(shown(node.props))];
  }
  const view = (): Node[] => nodes(DownloadsView());
  async function click(found: Node | undefined): Promise<void> {
    assert.ok(found);
    (found.props.onClick as () => void)();
    await new Promise(setImmediate);
  }
  return { ...queue, calls, errors, view, click };
}

test('Downloads shows names instead of identities, and removes exactly the chosen item', async () => {
  const h = harness();
  h.receiveInstalls(
    queueSnapshot({
      active: active('game_publish', 0),
      items: [
        {
          queue_id: 'queued/id',
          state_id: 'queued',
          kind: 'loader',
          title: label,
          label,
          summary: 'Waiting to install',
          detail: '',
          position: 1,
          total: 1,
          install_item: loader,
          remove_action: { action: 'remove_from_queue', label: 'Remove from queue', enabled: true },
        },
      ],
    }),
  );
  const view = h.view();
  assert.equal(view.filter((node) => node.type === 'Item' && node.props.title === label).length, 2);
  assert.equal(view.find((node) => node.type === 'Meter')?.props.value, 80);
  assert.ok(view.every((node) => node.props.children !== loader.version_id));
  await h.click(view.find((node) => node.props.label === 'Remove from queue'));
  assert.deepEqual(h.calls, [['DELETE', '/install/queue/queued%2Fid']]);
});

test('a failure stays until the queue drops it, and can be tried again or dismissed', async () => {
  const h = harness();
  const failure = {
    failed_at_ms: 1,
    queue_id: 'failed-queue',
    install_id: 'failed-install',
    operation_id: 'failed-operation',
    label: 'Minecraft',
    install_item: { version_id: '1.20.1' },
    failure_view_model: {
      state_id: 'failed',
      title: 'Install failed',
      tone: 'err' as const,
      summary: 'Download failed',
      details: [],
      retry_action: { action: 'retry' as const, label: 'Try again', enabled: true },
      dismiss_action: { action: 'dismiss' as const, label: 'Dismiss', enabled: true },
    },
  };
  h.receiveInstalls(queueSnapshot({ failures: [failure] }));
  const button = (text: string) => h.view().find((node) => node.props.onClick && node.props.children === text);
  await h.click(button('Try again'));
  await h.click(button('Dismiss'));
  assert.deepEqual(h.calls, [
    ['POST', '/install/queue/retry', { kind: 'vanilla', version_id: '1.20.1' }],
    ['DELETE', '/install/queue/failures/failed-operation'],
  ]);
  assert.equal(h.downloadFailures.value.length, 1);
  h.receiveInstalls(queueSnapshot());
  assert.equal(h.downloadFailures.value.length, 0);
  assert.deepEqual(h.errors, []);
});

test('the meter of an install never goes back, and the next one begins again', () => {
  const h = harness();
  const pct = (next: InstallQueueActiveViewModel) => {
    h.receiveInstalls(queueSnapshot({ active: next }));
    return h.activeDownload.value!.pct;
  };
  const half = pct(active('assets', 50));
  assert.ok(half > 35);
  assert.equal(pct(active('java_runtime', 10)), half);
  assert.equal(pct(active('client_jar', 0, { install_id: 'second' })), 3);
});
