import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, loadSource, requireDependency } from './source';
import { queueSnapshot } from './wire';
import type { ActiveDownload } from '../src/install/queue';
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
  platform: 'windows',
  arch: 'x86_64',
  notes_url: '',
  action_url: '',
  checksum_url: null,
  action_label: 'Download update',
  checked_at: '2026-09-27T10:00:00Z',
};

function flow(phase: UpdateFlow['phase'], message = '', terminal = false): UpdateFlow {
  return {
    phase,
    version: '1.1.0',
    received_bytes: 100,
    total_bytes: 100,
    percent: 100,
    message,
    supported: true,
    can_check: !terminal && (phase === 'idle' || phase === 'failed'),
    can_download: !terminal && (phase === 'idle' || phase === 'failed'),
    can_apply: phase === 'ready',
    can_restart: terminal || phase === 'restart-pending',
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
    downloadQueue: signal(queueSnapshot()),
  };
  const updater = loadSource<typeof import('../src/update/updater')>('update/updater.ts', {
    'app/local-state': { local: { dismissedUpdateVersion: '' }, saveLocalState() {} },
    'update/api': apiModule('update/api.ts', (method, path, body) => {
      calls.push(`${method} ${path}`);
      if (body) bodies.push(structuredClone(body));
      return h.answer();
    }),
    'app/toast': { toast: (message: string) => notices.push(message), errMessage: (error: Error) => error.message },
    'platform/native': {
      hasNativeDesktopRuntime: () => true,
      openExternalURL: async () => {},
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
    'ui/Icons': { Icon: 'Icon' },
    'ui/SettingsSheet': { SettingRow: 'SettingRow', SettingsSection: 'SettingsSection' },
    'ui/format': { formatBytes: String },
    'platform/native': { hasNativeDesktopRuntime: () => true, openExternalURL: async () => {} },
    'app/toast': { toast() {}, errMessage: String },
  };
  return nodes(
    surface === 'widget'
      ? loadSource<typeof import('../src/update/UpdateWidget')>('update/UpdateWidget.tsx', stubs).UpdateWidget()
      : loadSource<typeof import('../src/settings/AboutSettingsSection')>(
          'settings/AboutSettingsSection.tsx',
          stubs,
        ).AboutSettingsSection(),
  );
}

for (const surface of ['widget', 'about'] as const) {
  test(`${surface} installation failure offers restart while a failed download can retry`, async () => {
    for (const terminal of [true, false]) {
      const h = harness();
      h.receive(flow('failed', 'Update failed.', terminal));
      const primary = renderControls(h, surface).find(
        (node) => node.type === 'Button' && node.props.variant === 'primary',
      );
      assert.ok(primary);
      assert.equal(primary.props.children, terminal ? 'Restart now' : 'Try again');
      (primary.props.onClick as () => void)();
      await settle();
      assert.equal(h.restarts, terminal ? 1 : 0);
      assert.deepEqual(h.calls, terminal ? [] : ['POST /update/download']);
    }
  });
}

test('an update is downloaded, installed when asked and restarted into once it is in place', async () => {
  const h = harness();
  await h.updater.startUpdateDownload();
  assert.deepEqual(h.bodies, [{ version: '1.1.0' }]);
  h.receive(flow('downloading'));
  h.receive(flow('ready'));
  assert.deepEqual(h.calls, ['POST /update/download']);
  await h.updater.applyUpdateAndRestart();
  assert.deepEqual(h.calls, ['POST /update/download', 'POST /update/apply']);
  h.receive(flow('applying'));
  assert.equal(h.restarts, 0);
  h.receive(flow('restart-pending'));
  await settle();
  assert.equal(h.restarts, 1);
  assert.equal(h.updater.updateRestartRequested.value, true);
});

test('an update that is in place when the window opens does not restart Axial by itself', async () => {
  const h = harness();
  h.receive(flow('restart-pending'));
  await settle();
  assert.equal(h.restarts, 0);
});

const busy: Record<string, (h: ReturnType<typeof harness>, active: boolean) => void> = {
  download: ({ store }, active) => {
    store.activeDownload.value = active ? ({} as ActiveDownload) : null;
  },
  queue: ({ store }, active) => {
    const { view_model } = queueSnapshot();
    store.downloadQueue.value = queueSnapshot({ view_model: { ...view_model, queued_count: active ? 1 : 0 } });
  },
  launch: ({ store }, active) => {
    store.launchState.value = active ? { status: 'preparing', instanceId: 'a', label: '' } : { status: 'idle' };
  },
  game: ({ store }, active) => {
    store.launchSessions.value = active ? { a: {} as SessionSnapshot } : {};
  },
};

for (const [activity, set] of Object.entries(busy)) {
  test(`an update is not installed during a ${activity}, but once after it when asked for`, async () => {
    const h = harness();
    set(h, true);
    h.receive(flow('ready'));
    await h.updater.applyUpdateAndRestart();
    assert.deepEqual(h.calls, []);
    assert.match(h.notices[h.notices.length - 1]!, /Finish downloads and close running games/);

    h.receive(flow('idle'));
    await h.updater.downloadAndInstallUpdate();
    h.receive(flow('downloading'));
    h.receive(flow('ready'));
    assert.deepEqual(h.calls, ['POST /update/download']);
    set(h, false);
    set(h, true);
    set(h, false);
    h.receive(flow('applying'));
    assert.deepEqual(h.calls, ['POST /update/download', 'POST /update/apply']);
  });
}

test('a request without an answer is not repeated, and the update goes on as it stands', async () => {
  const h = harness();
  h.answer = async () => {
    throw new Error('Connection lost');
  };
  await h.updater.downloadAndInstallUpdate();
  assert.deepEqual(h.notices, ['Update request failed: Connection lost']);
  h.receive(flow('downloading'));
  h.receive(flow('ready'));
  assert.deepEqual(h.calls, ['POST /update/download']);
});

test('a check says what it found, and a background check stays quiet', async () => {
  const h = harness();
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
  assert.equal(h.notices[1], 'Failed to check updates: Offline');
});

test('the update dock owns a visible failure and the toast covers a collapsed dock', () => {
  for (const playing of [false, true]) {
    const h = harness();
    busy.game(h, playing);
    h.receive(flow('applying'));
    h.receive(flow('failed', 'Installation failed.'));
    assert.deepEqual(h.notices, playing ? ['Installation failed.'] : []);
    const dock = renderControls(h, 'widget').find((node) => node.props.class === 'cp-update-dock');
    assert.equal(dock?.props['data-tone'], 'err');
    assert.match(String(dock?.props['aria-label']), /Update failed/);
  }
});
