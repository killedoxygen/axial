import { route } from '../../app/route';
import { showChoice } from '../../ui/Dialog';
import { toast, errMessage } from '../../app/toast';
import { signal } from '@preact/signals';

export type ResourceMutationState =
  { status: 'idle' } | { status: 'asking' } | { status: 'pending'; label: string } | { status: 'error'; error: string };

/** Puts a question before the work, or into it. Nothing runs until it is answered. */
export type Ask = <T>(question: () => Promise<T>) => Promise<T>;

const mutations = signal<ReadonlyMap<string, ResourceMutationState>>(new Map());
const idleMutation: ResourceMutationState = { status: 'idle' };

export function resourceMutationState(instanceId: string): ResourceMutationState {
  return mutations.value.get(instanceId) ?? idleMutation;
}

/** Owns only the in-flight UI intent. Backend admission remains authoritative. */
export async function runResourceMutation(
  instanceId: string,
  label: string,
  action: (ask: Ask) => Promise<void>,
): Promise<void> {
  const { status } = resourceMutationState(instanceId);
  if (status === 'pending' || status === 'asking') {
    toast('Wait for the current file action to finish.', 'info');
    return;
  }
  const set = (state: ResourceMutationState): void => {
    mutations.value = new Map(mutations.value).set(instanceId, state);
  };
  set({ status: 'pending', label });
  try {
    await action(async (question) => {
      set({ status: 'asking' });
      const answer = await question();
      if (answer) set({ status: 'pending', label });
      return answer;
    });
    const next = new Map(mutations.value);
    next.delete(instanceId);
    mutations.value = next;
  } catch (err) {
    const error = `${label}: ${errMessage(err)}`;
    set({ status: 'error', error });
    const page = route.value;
    if (page.name !== 'instance' || page.id !== instanceId) toast(error, 'err');
  }
}

export async function confirmDeleteItems({
  count,
  itemLabel,
  message,
}: {
  count: number;
  itemLabel: string;
  message: string;
}): Promise<boolean> {
  if (count <= 0) return false;
  const label = count === 1 ? itemLabel : `${itemLabel}s`;
  const choice = await showChoice<'delete'>(
    message,
    [{ value: 'delete', label: `Delete ${label}`, variant: 'danger' }],
    { title: count === 1 ? `Delete ${itemLabel}` : `Delete selected ${label}` },
  );
  return choice === 'delete';
}

export async function runBulkMutation<T>({
  items,
  action,
  success,
  partial,
  onDone,
  onFailure,
}: {
  items: T[];
  action: (item: T) => Promise<void>;
  /** Null when `onDone` reports it. */
  success: (count: number) => string | null;
  partial: (done: number, total: number, err: unknown) => string;
  onDone: () => void;
  onFailure?: () => void;
}): Promise<void> {
  if (items.length === 0) return;
  let done = 0;
  try {
    for (const item of items) {
      await action(item);
      done += 1;
    }
  } catch (err) {
    onFailure?.();
    throw new Error(partial(done, items.length, err));
  }
  const message = success(done);
  if (message) toast(message);
  onDone();
}

export function partialFailureMessage(action: string, done: number, total: number, err: unknown): string {
  return `${action} confirmed for ${done} of ${total}. Look at the list before trying again. Last error: ${errMessage(err)}`;
}
