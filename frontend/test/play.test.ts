import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, isApiError, launchActions, loadSource as source } from './source';
import { configView, enrichedInstance } from './wire';
import type { SessionSnapshot } from '../src/generated/SessionSnapshot';

const KEY = '9eb6ce58-c29a-44bc-a290-aea8973e9bdb';
const flush = (): Promise<void> => new Promise((done) => setImmediate(done));

function timers() {
  let next = 0;
  const pending = new Map<number, { callback: () => void; delay: number }>();
  return {
    pending,
    setTimeout(callback: () => void, delay: number): number {
      pending.set(++next, { callback, delay });
      return next;
    },
    clearTimeout: (id: number) => pending.delete(id),
    run(): void {
      const [id, timer] = pending.entries().next().value ?? assert.fail('expected a pending timeout');
      pending.delete(id);
      timer.callback();
    },
  };
}

function refusal(status: number, message: string): Error {
  return Object.assign(new Error(message), { name: 'ApiError', status });
}

function session(phase: SessionSnapshot['phase'], overrides: Partial<SessionSnapshot> = {}): SessionSnapshot {
  const terminal = phase === 'exited';
  const playing = phase === 'running';
  return {
    session_id: 'session-1',
    instance_id: 'instance-1',
    revision: 1,
    phase,
    launched_at: '2026-09-08T08:00:00Z',
    started_at_ms: null,
    pid: null,
    process_alive: playing,
    stop_allowed: playing,
    exit_code: null,
    tree_settled: terminal,
    output_drained: terminal,
    boot_observed: true,
    notice: null,
    outcome: null,
    view_model: {
      state_id: phase,
      label: phase,
      progress_pct: 100,
      terminal,
      playing,
      process_live: playing,
      can_stop: playing,
    },
    ...overrides,
  };
}

function harness(answers: Record<string, (body: unknown) => unknown> = {}, saved: Promise<boolean> | null = null) {
  const state = source<typeof import('../src/launch/state')>('launch/state.ts');
  const library = source<typeof import('../src/instances/state')>('instances/state.ts');
  const settings = source<typeof import('../src/settings/state')>('settings/state.ts');
  settings.config.value = configView();
  library.instances.value = [enrichedInstance({ id: 'instance-1' })];
  library.selectedInstanceId.value = 'instance-1';
  const calls: string[] = [];
  const errors: string[] = [];
  const sounds: string[] = [];
  const music: string[] = [];
  const reasons: (string | undefined)[] = [];
  const clock = timers();
  const document = Object.assign(new EventTarget(), { hidden: false });
  const launch = source<typeof import('../src/launch/controller')>(
    'launch/controller.ts',
    {
      'platform/transport': { isApiError },
      'app/sound': { Sound: { ui: (sound: string) => sounds.push(sound) } },
      'music/music': { Music: { suppress: () => music.push('quiet'), unsuppress: () => music.push('back') } },
      'app/toast': { showError: (message: string) => errors.push(message), errMessage: (e: Error) => e.message },
      'app/route': { openAccountSwitcher: (reason?: string) => reasons.push(reason) },
      'settings/state': settings,
      'instances/state': library,
      'settings/autosave': { flushEdits: async () => saved ?? true },
      'launch/action': launchActions(),
      'launch/state': state,
      'launch/api': apiModule('launch/api.ts', async (method, path, body) => {
        calls.push(path);
        const answer = answers[path] ?? assert.fail(`Unexpected ${method} ${path}`);
        return answer(body);
      }),
    },
    { window: clock, document, crypto: { randomUUID: () => KEY }, Date },
  );
  return { ...state, ...library, launch, calls, errors, sounds, music, reasons, clock, document };
}

test('Play saves the settings first, and a failed save prevents the launch', async () => {
  let save!: (saved: boolean) => void;
  const h = harness({}, new Promise((resolve) => (save = resolve)));
  const work = h.launch.launchGame();
  assert.equal(h.launchState.value.status, 'preparing');
  await flush();
  save(false);
  await work;
  assert.deepEqual(h.calls, []);
  assert.equal(h.launchState.value.status, 'idle');
  assert.match(h.errors[0], /save settings/);
});

test('a game is announced once and has a row from its start until it has ended', async () => {
  const h = harness({ '/launch': () => session('starting') });
  await h.launch.launchGame();
  assert.equal(h.launchState.value.status, 'preparing');
  h.launch.receiveSessions([session('starting')]);
  assert.equal(h.launchState.value.status, 'idle');
  assert.equal(h.launchSessions.value['instance-1']?.phase, 'starting');
  h.launch.receiveSessions([session('running')]);
  h.launch.receiveSessions([session('running', { revision: 2 })]);
  assert.deepEqual(h.sounds, ['launchSuccess']);
  assert.equal(h.instances.value[0].last_played_at, session('running').launched_at);
  const notice = { message: 'The game crashed.', detail: null, details: [], tone: 'err' as const };
  h.launch.receiveSessions([session('exited', { notice })]);
  assert.deepEqual(Object.keys(h.launchSessions.value), []);
  assert.equal(h.launchNotices.value['instance-1']?.message, notice.message);
  assert.deepEqual(h.music, ['quiet', 'back']);
});

test('what happened before the window opened makes no sound and shows no ended game', () => {
  const h = harness();
  const other = { session_id: 'session-2', instance_id: 'instance-2' };
  h.launch.receiveSessions([session('running'), session('exited', other)]);
  assert.deepEqual(h.sounds, []);
  assert.deepEqual(Object.keys(h.launchSessions.value), ['instance-1']);
});

test('a refused launch gives Play back and is not asked about', async () => {
  const h = harness({
    '/launch': () => {
      throw refusal(503, 'Too many launches.');
    },
  });
  await h.launch.launchGame();
  assert.deepEqual(h.calls, ['/launch']);
  assert.deepEqual(h.errors, ['Too many launches.']);
  assert.equal(h.launchState.value.status, 'idle');
});

test('Play without an account asks who is playing, even when the refusal got lost', async () => {
  const refused = { error: 'Choose an account.', code: 'no_account' };
  const answers: Record<string, () => unknown>[] = [
    {
      '/launch': () => {
        throw Object.assign(refusal(409, refused.error), { payload: refused });
      },
    },
    {
      '/launch': () => {
        throw new TypeError('connection lost');
      },
      [`/launch/intents/${KEY}`]: () => ({ state: 'rejected', ...refused }),
    },
  ];
  for (const answer of answers) {
    const h = harness(answer);
    await h.launch.launchGame();
    assert.deepEqual(h.reasons, [refused.error]);
    assert.ok(!h.errors.includes(refused.error));
    assert.equal(h.launchState.value.status, 'idle');
  }
});

test('a lost answer is asked for instead of launching again', async () => {
  let known = false;
  const h = harness({
    '/launch': () => {
      throw new Error('Connection lost');
    },
    [`/launch/intents/${KEY}`]: () => {
      if (!known) throw new Error('Connection lost');
      return { state: 'accepted', session: session('starting') };
    },
  });
  const work = h.launch.launchGame();
  await flush();
  known = true;
  h.clock.run();
  await work;
  h.launch.receiveSessions([session('running')]);
  assert.deepEqual(h.calls, ['/launch', `/launch/intents/${KEY}`, `/launch/intents/${KEY}`]);
  assert.equal(h.launchSessions.value['instance-1']?.phase, 'running');
  assert.deepEqual(h.sounds, ['launchSuccess']);
});

test('a launch request that never arrived gives Play back', async () => {
  const h = harness({
    '/launch': () => {
      throw new Error('Connection lost');
    },
    [`/launch/intents/${KEY}`]: () => {
      throw refusal(404, 'The instance was not found.');
    },
  });
  await h.launch.launchGame();
  assert.equal(h.launchState.value.status, 'idle');
  assert.match(h.errors[h.errors.length - 1] ?? '', /got lost/);
});

test('Quick Play pins the version it was chosen for and sends only the chosen target', async () => {
  const sent: Array<Record<string, unknown>> = [];
  const h = harness({
    '/launch': (body) => {
      sent.push(body as Record<string, unknown>);
      return session('starting');
    },
  });
  const target = { kind: 'world' as const, name: 'My World' };
  const instance = h.instances.value[0];
  await h.launch.quickPlay(instance, target);
  assert.equal(sent.length, 0);
  h.updateInstanceInList({ ...instance, launch_action: { ...instance.launch_action, quick_play: true } });
  await h.launch.quickPlay(instance, target);
  assert.equal(sent[0].version_id, instance.version_id);
  assert.deepEqual(sent[0].quick_play, target);
  assert.equal(sent.length, 1);
});

test('warming ignores brief selections and yields to Play', () => {
  const h = harness({ '/launch/prepare/instance-1': () => null });
  h.launch.warmGame('instance-1')?.();
  assert.equal(h.clock.pending.size, 0);
  h.launch.warmGame('instance-1');
  h.clock.run();
  assert.deepEqual(h.calls, ['/launch/prepare/instance-1']);
  h.launch.warmGame('instance-1');
  h.launchState.value = { status: 'preparing', instanceId: 'instance-1', label: '' };
  h.clock.run();
  assert.deepEqual(h.calls, ['/launch/prepare/instance-1']);
});

test('only the current selection is warmed when the launcher becomes visible, and once more when busy', async () => {
  const h = harness({ '/launch/prepare/second': () => 2250 });
  h.document.hidden = true;
  const leave = h.launch.warmGame('first');
  h.clock.run();
  leave?.();
  h.launch.warmGame('second');
  h.clock.run();
  assert.deepEqual(h.calls, []);
  h.document.hidden = false;
  h.document.dispatchEvent(new Event('visibilitychange'));
  h.clock.run();
  await flush();
  assert.equal([...h.clock.pending.values()][0].delay, 2250);
  h.clock.run();
  await flush();
  assert.equal(h.clock.pending.size, 0);
  assert.deepEqual(h.calls, ['/launch/prepare/second', '/launch/prepare/second']);
});
