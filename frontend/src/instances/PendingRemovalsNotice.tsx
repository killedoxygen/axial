import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { Button, Notice } from '../ui/Atoms';
import { instances, unfinishedRemovals } from './state';
import { finishRemoval } from './detail/instance-actions';
import type { DeletionSnapshot } from '../generated/DeletionSnapshot';

function Removal({ removal }: { removal: DeletionSnapshot }): JSX.Element {
  const [busy, setBusy] = useState(false);
  const restore = removal.status === 'pending_restore';
  const name = instances.value.find((instance) => instance.id === removal.instance_id)?.name ?? removal.instance_id;
  const finish = async (): Promise<void> => {
    setBusy(true);
    await finishRemoval(removal);
    setBusy(false);
  };
  return (
    <Notice
      tone="warn"
      title={name}
      actions={
        <Button size="sm" variant="secondary" busy={busy} disabled={busy} onClick={() => void finish()}>
          {restore ? 'Restore instance' : 'Finish cleanup'}
        </Button>
      }
    >
      <p>
        {restore
          ? 'Removal did not commit. The instance can be restored.'
          : 'Removal committed. File cleanup is unfinished.'}{' '}
        {removal.intent === 'keep_files' ? 'Original choice: keep files.' : 'Original choice: delete files.'}
      </p>
    </Notice>
  );
}

/** Unfinished instance removals: what happened to each, and the way to settle it, on one line. */
export function PendingRemovalsNotice(): JSX.Element | null {
  const removals = unfinishedRemovals.value;
  if (removals.length === 0) return null;
  return (
    <section class="cp-removals" aria-label="Unfinished instance removals">
      {removals.map((removal) => (
        <Removal key={removal.operation_id} removal={removal} />
      ))}
    </section>
  );
}
