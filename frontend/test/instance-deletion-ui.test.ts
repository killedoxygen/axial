import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, isApiError, loadSource } from './source';
import { enrichedInstance } from './wire';

const instance = (id = 'a') => enrichedInstance({ id, name: `World ${id}` });

const apiError = (message: string): Error => Object.assign(new Error(message), { name: 'ApiError', status: 409 });

function harness() {
  const removals: string[] = [];
  const toasts: string[] = [];
  const h = {
    removals,
    toasts,
    choice: 'delete-files' as string | null,
    answer: async (_id: string): Promise<void> => undefined,
    done: 0,
  };
  const stubs = {
    'app/route': { route: { value: { name: 'instances' } } },
    'platform/transport': { isApiError },
    'instances/api': apiModule('instances/api.ts', async (method, path) => {
      removals.push(`${method} ${path}`);
      return h.answer(path);
    }),
    'instances/state': { updateInstanceInList: () => undefined },
    'app/toast': {
      errMessage: (error: Error) => error.message,
      toast: (message: string) => toasts.push(message),
      toastFolder: (message: string, detail: string) => toasts.push(`${message} ${detail}`),
    },
    'ui/Dialog': { showChoice: async () => h.choice },
  };
  const actions = loadSource<typeof import('../src/instances/detail/instance-actions')>(
    'instances/detail/instance-actions.ts',
    { ...stubs, 'instances/detail/bulk-actions': loadSource('instances/detail/bulk-actions.ts', stubs) },
  );
  return Object.assign(h, {
    remove: (...ids: string[]) =>
      ids.length > 1
        ? actions.deleteInstancesFlow(ids.map(instance), () => void h.done++)
        : actions.deleteInstanceFlow(instance(ids[0]), () => void h.done++),
  });
}

test('an instance is removed once with the chosen handling of its files', async () => {
  const h = harness();
  await h.remove('a');
  h.choice = 'keep-files';
  await h.remove('a');
  assert.match(h.toasts[1]!, /instances\/a/);
  h.choice = null;
  await h.remove('a');
  assert.deepEqual(h.removals, ['DELETE /instances/a?keep_files=false', 'DELETE /instances/a?keep_files=true']);
  assert.equal(h.done, 2);
});

test('a refused removal says why, and a lost answer is not repeated', async () => {
  const h = harness();
  for (const [error, told] of [
    [apiError('This instance is in use.'), /^Could not remove the instance: This instance is in use\.$/],
    [new Error('Connection lost'), /Check Instances before trying again/],
  ] as const) {
    h.removals.length = 0;
    h.answer = async () => {
      throw error;
    };
    await h.remove('a');
    assert.equal(h.removals.length, 1);
    assert.match(h.toasts.pop()!, told);
    assert.equal(h.done, 0);
  }
});

test('removing several instances stops at the first that stays', async () => {
  const h = harness();
  h.answer = async (path) => {
    if (path.startsWith('/instances/b?')) throw apiError('This instance is in use.');
  };
  await h.remove('a', 'b', 'c');
  assert.equal(h.removals.length, 2);
  assert.equal(h.done, 0);
  assert.match(h.toasts[0]!, /Removal confirmed for 1 of 3.*in use/);
});
