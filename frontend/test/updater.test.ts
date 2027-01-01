import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, loadSource, pageParts, requireDependency } from './source';
import type { ActiveDownload } from '../src/install/queue';
import type { InstallQueuedItemViewModel } from '../src/generated/InstallQueuedItemViewModel';
import type { SessionSnapshot } from '../src/generated/SessionSnapshot';
import type { UpdateFlow } from '../src/generated/UpdateFlow';
import type { UpdateInfo } from '../src/generated/UpdateInfo';
import type { LaunchState } from '../src/launch/state';

const jsx: typeof import('preact/jsx-runtime') = requireDependency('preact/jsx-runtime');
const { signal }: typeof import('@preact/signals') = requireDependency('@preact/signals');
const settle = (): Promise<void> => new Promise((done) => setImmediate(done));

const info: UpdateInfo = {
  current_version: '1.0.0',
  latest_version: '1.1.0',
  available: true,
  notes_url: '',
  checked_at: '2026-09-27T10:00:00Z',
};

function flow(phase: UpdateFlow['phase'], message = ''): UpdateFlow {
  return {
    phase,
    version: '1.1.0',
    received_bytes: 100,
    total_bytes: 100,
    percent: 100,
    message,
    supported: true,
    can_check: phase === 'idle' || phase === 'failed',
    can_download: phase === 'idle' || phase === 'failed',
    can_apply: phase === 'ready',
  };
}

function harness() {
  const calls: string[] = [];
  const bodies: unknown[] = [];
  const notices: string[] = [];
  const h = { restarts: 0, answer: async (): Promise<unknown> => undefined };
  const store = {
    appVersion: signal('1.0.0'),
    launchState: signal<LaunchState>({ status: 'idle' }),
    launchSessions: signal<Record<string, SessionSnapshot>>({}),
    activeDownload: signal<ActiveDownload | null>(null),
    downloadQueue: signal<InstallQueuedItemViewModel[]>([]),
  };
  const updater = loadSource<typeof import('../src/update/updater')>('update/updater.ts', {
    'app/local-state': { local: { dismissedUpdateVersion: '' }, saveLocalState() {} },
    'update/api': apiModule('update/api.ts', (method, path, body) => {
      calls.push(`${method} ${path}`);
      if (body) bodies.push(structuredClone(body));
      return h.answer();
    }),
    'app/open-link': { openLink: async () => {} },
    'app/toast': { toast: (message: string) => notices.push(message), errMessage: (error: Error) => error.message },
    'platform/native': {
      hasNativeDesktopRuntime: () => true,
      requestNativeAppRestart: async () => {
        h.restarts++;
        return true;
      },
    },
    'app/store': store,
    'launch/state': store,
    'install/queue': store,
    'app/sound': { Sound: { ui() {} } },
  });
  const receive = (next: UpdateFlow): void => updater.receiveUpdate({ info, flow: next });
  receive(flow('idle'));
  return Object.assign(h, { updater, store, calls, bodies, notices, receive });
}

interface Node {
  type: unknown;
  props: Record<string, unknown>;
}

function nodes(value: unknown): Node[] {
  if (Array.isArray(value)) return value.flatMap(nodes);
  if (!value || typeof value !== 'object' || !('props' in value)) return [];
  const node = value as Node;
  if (typeof node.type === 'function') return nodes(node.type(node.props));
  return [node, ...Object.values(node.props).flatMap(nodes)];
}

function renderControls(h: ReturnType<typeof harness>, surface: 'widget' | 'about'): Node[] {
  const stubs = {
    'preact/jsx-runtime': jsx,
    'preact/hooks': {
      useState: () => [true, () => {}],
      useRef: () => ({ current: null }),
      useEffect() {},
    },
    'update/updater': h.updater,
    'app/store': h.store,
    'ui/Atoms': { Button: 'Button', Meter: 'Meter', Ring: 'Ring', Chip: 'Chip' },
    'ui/Face': { Face: 'Face' },
    'ui/Item': { Item: 'Item' },
    'ui/Page': pageParts,
    'ui/Icons': { Icon: 'Icon' },
    'ui/format': { formatBytes: String },
    'platform/native': { hasNativeDesktopRuntime: () => true },
    'app/open-link': { openLink: async () => {} },
    'app/toast': { toast() {}, errMessage: String },
  };
  const controls = {
    ...stubs,
    'update/UpdateButton': loadSource('update/UpdateButton.tsx', stubs),
  };
  return nodes(
    surface === 'widget'
      ? loadSource<typeof import('../src/update/UpdateWidget')>('update/UpdateWidget.tsx', controls).UpdateWidget()
      : loadSource<typeof import('../src/settings/AboutSettingsSection')>(
          'settings/AboutSettingsSection.tsx',
          controls,
        ).AboutSettingsSection(),
  );
}

for (const surface of ['widget', 'about'] as const) {
  test(`${surface} lets an update that was asked for and failed be tried again`, async () => {
    const h = harness();
    h.updater.updateAndRestart();
    h.receive(flow('downloading'));
    h.receive(flow('failed', 'Update failed.'));
    const primary = renderControls(h, surface).find(
      (node) => node.type === 'Button' && node.props.variant === 'primary',
    );
    assert.ok(primary);
    assert.equal(primary.props.children, 'Try again');
    h.calls.length = 0;
    (primary.props.onClick as () => void)();
    await settle();
    assert.deepEqual(h.calls, ['POST /update/download']);
  });
}

test('an update comes and installs by itself, and waits for the next start', async () => {
  const h = harness();
  assert.deepEqual(h.bodies, [{ version: '1.1.0' }]);
  for (const phase of ['downloading', 'ready', 'applying'] as const) {
    h.receive(flow(phase));
    assert.equal(h.updater.updateShows(), false);
  }
  assert.deepEqual(h.calls, ['POST /update/download', 'POST /update/apply']);
  h.receive(flow('restart-pending'));
  await settle();
  assert.equal(h.updater.updateShows(), true);
  assert.deepEqual([h.restarts, h.notices], [0, []]);
});

test('an update that could not come by itself is offered without a word about it', async () => {
  const h = harness();
  h.receive(flow('downloading'));
  h.receive(flow('failed', 'Offline.'));
  await settle();
  assert.deepEqual(h.calls, ['POST /update/download']);
  assert.deepEqual([h.updater.updateShows(), h.updater.updatePhase(), h.notices], [true, 'idle', []]);
  h.updater.updateAndRestart();
  h.receive(flow('downloading'));
  h.receive(flow('ready'));
  h.receive(flow('applying'));
  h.receive(flow('restart-pending'));
  await settle();
  assert.equal(h.restarts, 1);
  assert.equal(h.updater.updateRestartRequested.value, true);
});

test('an update gives way to a game and comes after it', () => {
  const h = harness();
  h.receive(flow('downloading'));
  busy.game(h, true);
  h.receive(flow('idle'));
  assert.deepEqual(h.calls, ['POST /update/download']);
  busy.game(h, false);
  assert.deepEqual(h.calls, ['POST /update/download', 'POST /update/download']);
});

const busy: Record<string, (h: ReturnType<typeof harness>, active: boolean) => void> = {
  download: ({ store }, active) => {
    store.activeDownload.value = active ? ({} as ActiveDownload) : null;
  },
  queue: ({ store }, active) => {
    store.downloadQueue.value = active ? [{} as InstallQueuedItemViewModel] : [];
  },
  launch: ({ store }, active) => {
    store.launchState.value = active ? { status: 'preparing', instanceId: 'a', label: '' } : { status: 'idle' };
  },
  game: ({ store }, active) => {
    store.launchSessions.value = active ? { a: {} as SessionSnapshot } : {};
  },
};

for (const [activity, set] of Object.entries(busy)) {
  test(`an update does not install itself during a ${activity}, but once after it`, () => {
    const h = harness();
    h.receive(flow('downloading'));
    set(h, true);
    h.receive(flow('ready'));
    assert.deepEqual(h.calls, ['POST /update/download']);
    set(h, false);
    h.receive(flow('applying'));
    set(h, true);
    set(h, false);
    assert.deepEqual(h.calls, ['POST /update/download', 'POST /update/apply']);
  });
}

test('a check says what it found, and a background check stays quiet', async () => {
  const h = harness();
  h.receive(flow('restart-pending'));
  h.calls.length = 0;
  h.answer = async () => info;
  await h.updater.checkForUpdates();
  assert.deepEqual(h.calls, ['GET /update']);
  assert.deepEqual(h.notices, ['Update v1.1.0 available']);
  h.answer = async () => {
    throw new Error('Offline');
  };
  assert.equal(await h.updater.checkForUpdates({ silent: true }), null);
  assert.equal(h.updater.updateCheckState.value, 'error');
  assert.equal(h.notices.length, 1);
  await h.updater.checkForUpdates();
  assert.equal(h.notices[1], 'Could not check for updates: Offline');
});

test('a failure shows once: on the button, or in a notice while a game hides the button', async () => {
  for (const playing of [false, true]) {
    const h = harness();
    h.updater.updateAndRestart();
    busy.game(h, playing);
    h.receive(flow('applying'));
    h.receive(flow('failed', 'Installation failed.'));
    assert.deepEqual(h.notices, playing ? ['Installation failed.'] : []);
    const dock = renderControls(h, 'widget').find((node) => node.props.class === 'cp-update-dock');
    assert.equal(dock?.props['data-tone'], 'err');
    assert.match(String(dock?.props['aria-label']), /Update failed/);
  }
});
