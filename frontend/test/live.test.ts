import assert from 'node:assert/strict';
import test from 'node:test';
import { loadSource as source } from './source';
import { enrichedInstance } from './wire';
import type { Change } from '../src/generated/Change';

const flush = (): Promise<void> => new Promise((done) => setImmediate(done));

test('a broken connection is opened again and each one begins with the whole state', async () => {
  const sources: Array<{ url: string; closed: boolean; onmessage?(event: unknown): void; onerror?(): void }> = [];
  const waits: Array<{ callback: () => void; delay: number }> = [];
  let ticket = 0;
  class EventSource {
    closed = false;
    constructor(readonly url: string) {
      sources.push(this);
    }
    close(): void {
      this.closed = true;
    }
  }
  const { followEvents } = source<typeof import('../src/platform/events')>(
    'platform/events.ts',
    {
      'platform/transport': {
        apiEventSourceUrl: async (path: string) => {
          if (++ticket === 2) throw new Error('Not reachable');
          return `${path}?ticket=${ticket}`;
        },
      },
    },
    {
      EventSource,
      window: { setTimeout: (callback: () => void, delay: number) => waits.push({ callback, delay }) },
    },
  );
  const seen: number[] = [];
  followEvents<number>('/events', (value) => seen.push(value));
  await flush();
  sources[0].onmessage?.({ data: '1' });
  sources[0].onerror?.();
  assert.equal(sources[0].closed, true);
  waits.shift()?.callback();
  await flush();
  assert.equal(waits[0].delay, 500);
  waits.shift()?.callback();
  await flush();
  sources[1].onmessage?.({ data: '2' });
  assert.equal(sources[1].url, '/events?ticket=3');
  assert.deepEqual(seen, [1, 2]);
});

test('the launcher opens once installs, instances and games are known', async () => {
  let send!: (change: Change) => void;
  const received: string[] = [];
  const receiver = (part: string) => () => received.push(part);
  const live = source<typeof import('../src/app/live')>('app/live.ts', {
    'accounts/wardrobe-state': { receiveSkins: receiver('skins') },
    'activity/state': { receiveActivity: receiver('activity') },
    'import/state': { receiveImport: receiver('import') },
    'install/queue': { receiveInstalls: receiver('installs') },
    'instances/state': { receiveLibrary: receiver('library') },
    'launch/controller': { receiveSessions: receiver('sessions') },
    'update/updater': { receiveUpdate: receiver('update') },
    'platform/events': { followEvents: (_: string, onValue: typeof send) => (send = onValue) },
  });
  let open = false;
  void live.followChanges().then(() => (open = true));
  for (const part of ['sessions', 'import', 'installs']) send({ part, value: null } as unknown as Change);
  await flush();
  assert.equal(open, false);
  send({ part: 'library', value: null } as unknown as Change);
  await flush();
  assert.equal(open, true);
  assert.deepEqual(received, ['sessions', 'import', 'installs', 'library']);
});

test('an edit that was just saved is not replaced by an older library', () => {
  const state = source<typeof import('../src/instances/state')>('instances/state.ts');
  const read = { deletions: [], tones: [], registry_revision: 1 };
  state.receiveLibrary({ ...read, instances: [enrichedInstance({ revision: 1 }), enrichedInstance({ id: 'gone' })] });
  state.updateInstanceInList(enrichedInstance({ revision: 2, name: 'Renamed' }));
  state.receiveLibrary({ ...read, instances: [enrichedInstance({ revision: 1 })] });
  assert.deepEqual(
    state.instances.value.map((instance) => instance.name),
    ['Renamed'],
  );
});
