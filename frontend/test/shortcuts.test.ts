import assert from 'node:assert/strict';
import test from 'node:test';

import { comboMatches, effectiveCombos, shortcutById, shortcutKeys } from '../src/app/shortcuts';
import { launchActions, loadSource } from './source';
import { enrichedInstance } from './wire';

test('Play on an instance page targets the displayed instance even after a different selection', () => {
  const state = loadSource<typeof import('../src/instances/state')>('instances/state.ts');
  state.instances.value = ['first', 'second'].map((id) => enrichedInstance({ id }));
  state.selectInstance('first');
  const launches: (string | null)[] = [];
  const shortcuts = loadSource<typeof import('../src/app/shortcuts')>('app/shortcuts.ts', {
    'app/route': { route: { value: { name: 'instance', id: 'second' } } },
    'instances/state': state,
    'launch/state': loadSource('launch/state.ts'),
    'launch/action': launchActions(),
    'launch/controller': { launchGame: () => launches.push(state.selectedInstanceId.value) },
    'app/sound': { Sound: { ui() {} } },
    'app/local-state': {},
    'platform/native': {},
  });
  shortcuts.shortcutById('launch-selected').run();
  assert.deepEqual(launches, ['second']);
});

function onPlatform(platform: string, run: () => void): void {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'navigator');
  Object.defineProperty(globalThis, 'navigator', { value: { platform, userAgent: platform }, configurable: true });
  try {
    run();
  } finally {
    if (original) Object.defineProperty(globalThis, 'navigator', original);
    else delete (globalThis as { navigator?: unknown }).navigator;
  }
}

const key = (init: KeyboardEventInit & { key: string }): KeyboardEvent =>
  ({ ctrlKey: false, shiftKey: false, altKey: false, metaKey: false, ...init }) as KeyboardEvent;

test('built-in shortcuts use Cmd and macOS symbols on a Mac', () => {
  onPlatform('MacIntel', () => {
    const settings = shortcutById('open-settings');
    assert.deepEqual(effectiveCombos(settings), [{ key: ',', meta: true }]);
    assert.deepEqual(shortcutKeys('open-settings'), ['command', ',']);
    const [combo] = effectiveCombos(settings);
    assert.ok(comboMatches(combo!, key({ key: ',', metaKey: true })));
    assert.ok(!comboMatches(combo!, key({ key: ',', ctrlKey: true })));
    assert.deepEqual(effectiveCombos(shortcutById('dismiss')), [{ key: 'Escape' }]);
  });
});

test('built-in shortcuts keep Ctrl elsewhere', () => {
  onPlatform('Win32', () => {
    const [combo] = effectiveCombos(shortcutById('new-instance'));
    assert.deepEqual(combo, { key: 'n', ctrl: true });
    assert.deepEqual(shortcutKeys('new-instance'), ['Ctrl', 'N']);
    assert.ok(comboMatches(combo!, key({ key: 'n', ctrlKey: true })));
  });
});
