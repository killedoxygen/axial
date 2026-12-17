import assert from 'node:assert/strict';
import test from 'node:test';
import { dismissToast, toast, toasts } from '../src/app/toast';

test('a repeated plain notice refreshes in place without hiding a different tone or explanation', () => {
  const id = toast('Settings saved');
  const first = toasts.value[0];
  const warning = toast('Settings saved', 'warn', { detail: 'Restart to apply.' });
  const other = toast('Settings saved', 'warn', { detail: 'The current game keeps its settings.' });
  assert.equal(toast('Settings saved'), id);
  assert.notEqual(toasts.value[0], first);
  assert.deepEqual(
    toasts.value.map((item) => item.id),
    [id, warning, other],
  );
  for (const item of toasts.value) dismissToast(item.id);
});

test('equal-looking offers keep independent callbacks and dismissal ownership', () => {
  const chosen: string[] = [];
  const offer = (name: string) =>
    toast('Selected', 'info', { actions: [{ label: 'Create', run: () => chosen.push(name) }] });
  const a = offer('A');
  const b = offer('B');
  dismissToast(a);
  assert.equal(toasts.value.length, 1);
  assert.equal(toasts.value[0]?.id, b);
  toasts.value[0]?.actions?.[0]?.run();
  assert.deepEqual(chosen, ['B']);
  dismissToast(b);
});
