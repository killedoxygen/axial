import assert from 'node:assert/strict';
import test from 'node:test';
import { apiModule, isApiError, loadSource, requireDependency } from './source';
import { enrichedInstance } from './wire';
import type { DeletionSnapshot } from '../src/generated/DeletionSnapshot';

const { signal }: typeof import('@preact/signals') = requireDependency('@preact/signals');

type Node = { type: unknown; props: Record<string, unknown> };

const instance = (id = 'a') => enrichedInstance({ id, name: `World ${id}` });

const unfinished = (status: DeletionSnapshot['status']): DeletionSnapshot => ({
  operation_id: 'earlier-operation',
  instance_id: 'a',
  intent: 'delete_files',
  status,
});

const apiError = (message: string): Error => Object.assign(new Error(message), { name: 'ApiError', status: 409 });

function nodes(value: unknown): Node[] {
  if (Array.isArray(value)) return value.flatMap(nodes);
  if (!value || typeof value !== 'object' || !('props' in value)) return [];
  const node = value as Node;
  if (typeof node.type === 'function') return nodes((node.type as (props: unknown) => unknown)(node.props));
  return [node, ...nodes(node.props.children), ...nodes(node.props.actions)];
}

function textOf(value: unknown): string {
  if (Array.isArray(value)) return value.map(textOf).join('');
  if (typeof value === 'string') return value;
  return value && typeof value === 'object' && 'props' in value ? textOf((value as Node).props.children) : '';
}

function harness() {
  const removals: DeletionSnapshot[] = [];
  const statusReads: string[] = [];
  const toasts: string[] = [];
  const questions: string[] = [];
  const unfinishedRemovals = signal<DeletionSnapshot[]>([]);
  const h = {
    removals,
    statusReads,
    toasts,
    questions,
    unfinishedRemovals,
    choice: 'delete-files' as string | null,
    answer: async (removal: DeletionSnapshot): Promise<DeletionSnapshot> => removal,
    status: async (removal: DeletionSnapshot): Promise<DeletionSnapshot> => removal,
    done: 0,
  };
  const stubs = {
    'app/route': { route: { value: { name: 'instances' } } },
    'platform/transport': { isApiError },
    'instances/api': apiModule('instances/api.ts', async (method, path) => {
      const url = new URL(path, 'http://axial');
      if (method === 'GET') {
        statusReads.push(url.pathname);
        return h.status(removals[removals.length - 1]!);
      }
      assert.equal(method, 'DELETE');
      const removal: DeletionSnapshot = {
        operation_id: url.searchParams.get('operation_id')!,
        instance_id: url.pathname.slice('/instances/'.length),
        intent: url.searchParams.get('keep_files') === 'true' ? 'keep_files' : 'delete_files',
        status: 'removed',
      };
      removals.push(removal);
      return h.answer(removal);
    }),
    'instances/state': { unfinishedRemovals, instances: signal([instance()]), updateInstanceInList: () => undefined },
    'app/toast': {
      errMessage: (error: Error) => error.message,
      toast: (message: string) => toasts.push(message),
      toastFolder: (message: string, detail: string) => toasts.push(`${message} ${detail}`),
    },
    'ui/Dialog': {
      showChoice: async (question: string) => {
        questions.push(question);
        return h.choice;
      },
    },
  };
  const actions = loadSource<typeof import('../src/instances/detail/instance-actions')>(
    'instances/detail/instance-actions.ts',
    { ...stubs, 'instances/detail/bulk-actions': loadSource('instances/detail/bulk-actions.ts', stubs) },
    { crypto },
  );
  const { PendingRemovalsNotice } = loadSource<typeof import('../src/instances/PendingRemovalsNotice')>(
    'instances/PendingRemovalsNotice.tsx',
    {
      ...stubs,
      'preact/jsx-runtime': requireDependency('preact/jsx-runtime'),
      'preact/hooks': { useState: <T>(value: T) => [value, () => undefined] },
      'ui/Atoms': { Button: 'Button', Notice: 'Notice' },
      'instances/detail/instance-actions': actions,
    },
  );
  return Object.assign(h, {
    remove: (...ids: string[]) =>
      ids.length > 1
        ? actions.deleteInstancesFlow(ids.map(instance), () => void h.done++)
        : actions.deleteInstanceFlow(instance(ids[0]), () => void h.done++),
    notice: () => nodes(PendingRemovalsNotice()),
  });
}

test('an instance is removed once with the chosen handling of its files', async () => {
  const h = harness();
  h.choice = 'keep-files';
  await h.remove('a');
  assert.deepEqual(
    h.removals.map(({ instance_id, intent }) => [instance_id, intent]),
    [['a', 'keep_files']],
  );
  assert.equal(h.done, 1);
  assert.match(h.toasts[0]!, /instances\/a/);

  h.choice = null;
  await h.remove('a');
  assert.equal(h.removals.length, 1, 'a cancelled question removes nothing');
  assert.equal(h.done, 1);
});

test('an aborted removal does not leave the page of its instance', async () => {
  const h = harness();
  h.answer = async (removal) => ({ ...removal, status: 'aborted' });
  await h.remove('a');
  assert.equal(h.done, 0);
  assert.match(h.toasts[0]!, /aborted.*preserved/);
});

test('a lost answer asks how the removal stands and never repeats it', async () => {
  const h = harness();
  h.answer = async () => {
    throw new Error('Connection lost');
  };
  await h.remove('a');
  assert.equal(h.removals.length, 1);
  assert.deepEqual(h.statusReads, [`/instances/deletions/${h.removals[0]!.operation_id}`]);
  assert.equal(h.done, 1);

  h.status = h.answer;
  await h.remove('a');
  assert.equal(h.removals.length, 2);
  assert.equal(h.done, 1);
  assert.match(h.toasts[h.toasts.length - 1]!, /Could not remove the instance: Connection lost/);
});

test('a refused removal says why', async () => {
  const h = harness();
  h.answer = async () => {
    throw apiError('This instance is in use.');
  };
  await h.remove('a');
  assert.deepEqual(h.toasts, ['Could not remove the instance: This instance is in use.']);
  assert.deepEqual(h.statusReads, []);
  assert.equal(h.done, 0);
});

test('an interrupted removal is restored or finished with its own operation and choice', async () => {
  const cases = [
    ['pending_restore', 'Restore instance', /does not start another deletion/, 'aborted'],
    ['cleanup_pending', 'Finish cleanup', /already committed.*remaining files/, 'removed'],
  ] as const;
  for (const [status, label, question, result] of cases) {
    const h = harness();
    h.unfinishedRemovals.value = [unfinished(status)];
    h.choice = 'continue';
    h.answer = async (removal) => ({ ...removal, status: result });
    const button = h.notice().find((node) => node.type === 'Button')!;
    assert.equal(textOf(button), label);
    (button.props.onClick as () => void)();
    await new Promise(setImmediate);
    assert.match(h.questions[0]!, question);
    assert.deepEqual(h.removals, [{ ...unfinished(status), status: 'removed' }]);

    await h.remove('a');
    assert.equal(h.removals[1]!.operation_id, 'earlier-operation', 'removing it again continues the same removal');
    assert.equal(h.done, result === 'removed' ? 1 : 0);

    h.choice = null;
    await h.remove('a');
    assert.equal(h.removals.length, 2);
  }
});

test('removing several instances stops at the first that stays', async () => {
  const h = harness();
  h.answer = async (removal) => ({ ...removal, status: removal.instance_id === 'b' ? 'aborted' : 'removed' });
  await h.remove('a', 'b', 'c');
  assert.deepEqual(
    h.removals.map((removal) => removal.instance_id),
    ['a', 'b'],
  );
  assert.equal(h.done, 0);
  assert.match(h.toasts[h.toasts.length - 1]!, /Removal confirmed for 1 of 3.*aborted/);
});
