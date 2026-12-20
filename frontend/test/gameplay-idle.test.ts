import assert from 'node:assert/strict';
import test from 'node:test';
import { restDuringGameplay, whileVisible } from '../src/ui/use-now';

test('background gameplay stops presentation until focus returns, then refreshes once', () => {
  let focused = true;
  let intervals = 0;
  let refreshes = 0;
  const page = Object.assign(new EventTarget(), {
    hidden: false,
    hasFocus: () => focused,
    documentElement: { toggleAttribute() {} },
  });
  const shell = Object.assign(new EventTarget(), {
    setInterval: () => ++intervals,
    clearInterval: (id?: number) => {
      if (id !== undefined) intervals--;
    },
  });
  Object.assign(globalThis, { document: page, window: shell });
  const stop = whileVisible(() => refreshes++, 1000);
  const end = restDuringGameplay();
  assert.equal(intervals, 1);
  focused = false;
  shell.dispatchEvent(new Event('blur'));
  page.hidden = true;
  page.dispatchEvent(new Event('visibilitychange'));
  assert.equal(intervals, 0);
  focused = true;
  page.hidden = false;
  page.dispatchEvent(new Event('visibilitychange'));
  shell.dispatchEvent(new Event('focus'));
  assert.equal(intervals, 1);
  assert.equal(refreshes, 2);
  end();
  stop();
  assert.equal(intervals, 0);
  Reflect.deleteProperty(globalThis, 'document');
  Reflect.deleteProperty(globalThis, 'window');
});
