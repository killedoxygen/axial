import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, loadSource, type Call } from './source';
import { configView } from './wire';

/** One window on a backend that keeps what it is sent. */
function open(backend: { interface: unknown; config: ReturnType<typeof configView>; lose?: boolean }) {
  const calls: string[] = [];
  const notices: string[] = [];
  const answers: string[] = [];
  let close: () => void = () => assert.fail('The page does not listen for closing.');
  const call: Call = async (method, path, body) => {
    calls.push(`${method} ${path}`);
    if (path === '/config/interface-preferences') {
      if (method === 'PUT') backend.interface = JSON.parse(JSON.stringify(body));
      return backend.interface;
    }
    assert.equal(path, '/config');
    if (method === 'PUT') {
      backend.config = { ...backend.config, ...(body as object), revision: backend.config.revision + 1 };
      if (backend.lose) {
        backend.lose = false;
        throw new Error('Reply lost');
      }
    }
    return backend.config;
  };
  const settingsApi = apiModule('settings/api.ts', call);
  const toast = { toast: (text: string) => notices.push(text), errMessage: String };
  const localState = loadSource<typeof import('../src/app/local-state')>('app/local-state.ts', {
    'settings/api': settingsApi,
    'app/toast': toast,
  });
  const settings = loadSource<typeof import('../src/settings/state')>('settings/state.ts');
  settings.config.value = backend.config;
  const saving = loadSource<typeof import('../src/settings/autosave')>('settings/autosave.ts', {
    'preact/hooks': {},
    'settings/state': settings,
    'settings/api': settingsApi,
    'app/local-state': localState,
    'app/toast': toast,
    'platform/native': {
      saveEditsEventName: 'save',
      nativeEditsSaved: () => answers.push(JSON.stringify(backend)),
      onNativeEvent: async (_name: string, listener: () => void) => {
        close = listener;
      },
    },
  });
  return { ...localState, ...saving, config: settings.config, calls, notices, answers, close: () => close() };
}

const settle = () => new Promise((done) => setImmediate(done));

test('an interface preference is saved and comes back', async () => {
  const backend = { interface: null, config: configView() };
  const first = open(backend);
  first.local.theme = 'birch';
  first.saveLocalState();
  await first.flushLocalState();
  assert.equal(first.calls.length, 0, 'what is stored is not replaced before it is known');
  await first.loadLocalState();
  first.local.theme = 'nether';
  first.saveLocalState();
  first.local.route = { name: 'settings' };
  first.saveLocalState();
  await first.flushLocalState();
  assert.equal(first.calls.filter((call) => call.startsWith('PUT')).length, 1);

  const second = open(backend);
  await second.loadLocalState();
  assert.equal(second.local.theme, 'nether');
  assert.equal(second.local.route.name, 'settings');
  assert.equal(second.local.sounds, true);
});

test('settings are written in order and a lost reply is followed by a read', async () => {
  const backend = { interface: null, config: configView({ revision: 1 }), lose: true };
  const page = open(backend);
  const lost = assert.rejects(page.saveConfigPatch({ music_volume: 10 }), /Reply lost/);
  await page.saveConfigPatch({ music_track: 2 });
  await lost;
  assert.deepEqual(page.calls, ['PUT /config', 'GET /config', 'PUT /config']);
  assert.equal(page.config.value?.music_volume, 10);
  assert.equal(page.config.value?.music_track, 2);
});

test('closing saves what is still being typed before it is answered', async () => {
  const backend = { interface: null, config: configView({ revision: 1 }) };
  const page = open(backend);
  await page.loadLocalState();
  page.registerDraft(() => void page.saveConfigPatch({ music_volume: 42 }));
  await page.saveEditsOnClose();
  page.local.theme = 'end';
  page.saveLocalState();
  page.close();
  assert.equal(page.answers.length, 0);
  await settle();
  assert.equal(page.answers.length, 1);
  assert.match(page.answers[0], /"theme":"end"/);
  assert.match(page.answers[0], /"music_volume":42/);
});
