import { habit } from '../app/habits';
import { local, saveLocalState } from '../app/local-state';
import { dismissToast, toast } from '../app/toast';

const caution = 'create.enter-creates';
let pending: number | undefined;

export function dismissCreateOffer(): void {
  if (pending !== undefined) dismissToast(pending);
  pending = undefined;
}

/** Enter may mean "select" to someone who doesn't know the shortcut yet. */
export function enterCreates(name: string, create: () => void): boolean {
  dismissCreateOffer();
  if (habit('create.quick') >= 3 || local.quietCautions.includes(caution)) return true;
  const id = toast(`${name} selected`, 'info', {
    detail: 'Not created, in case you were only picking.',
    duration: 12_000,
    actions: [
      {
        label: 'Create it',
        primary: true,
        run: () => {
          if (pending !== id) return;
          pending = undefined;
          create();
        },
      },
      {
        label: "Don't warn again",
        title: 'Stops warnings like this in New instance',
        run: () => {
          local.quietCautions = [...new Set([...local.quietCautions, caution])].sort();
          saveLocalState();
        },
      },
    ],
  });
  pending = id;
  return false;
}
