import type { JSX } from 'preact';
import { useEffect } from 'preact/hooks';
import { Button, Notice } from '../ui/Atoms';
import { instances } from './state';
import { checkInstanceDeletionFlow, recoverInstanceDeletionFlow } from './detail/instance-actions';
import {
  deletionDiscoveryError,
  type DeletionObservation,
  instanceDeletions,
  refreshPendingInstanceDeletions,
} from './detail/deletions';

function statusLine(row: DeletionObservation): string {
  const outcome =
    row.status === 'pending_restore'
      ? 'Removal did not commit. The instance can be restored.'
      : row.status === 'cleanup_pending'
        ? 'Removal committed. File cleanup is unfinished.'
        : row.status === 'aborted'
          ? 'Removal aborted. The instance and its files were preserved.'
          : 'The removal result is unconfirmed. Check its status before trying again.';
  return `${outcome} ${row.intent === 'keep_files' ? 'Original choice: keep files.' : 'Original choice: delete files.'}`;
}

/** Unfinished instance removals: what happened to each, and the way to settle it, on one line. */
export function PendingRemovalsNotice(): JSX.Element | null {
  useEffect(() => {
    void refreshPendingInstanceDeletions().catch(() => undefined);
  }, []);
  const pending = instanceDeletions.value;
  const error = deletionDiscoveryError.value;
  if (pending.length === 0 && !error) return null;
  return (
    <section class="cp-removals" aria-label="Unfinished instance removals">
      {error && (
        <Notice
          tone="warn"
          title={error}
          actions={
            <Button
              size="sm"
              variant="secondary"
              onClick={() => void refreshPendingInstanceDeletions().catch(() => undefined)}
            >
              Check again
            </Button>
          }
        />
      )}
      {pending.map((row) => {
        const name = instances.value.find((instance) => instance.id === row.instance_id)?.name ?? row.instance_id;
        const canContinue = row.status === 'pending_restore' || row.status === 'cleanup_pending';
        return (
          <Notice
            key={row.operation_id}
            tone="warn"
            title={name}
            actions={
              <>
                <Button
                  size="sm"
                  variant="secondary"
                  busy={row.busy}
                  disabled={row.busy}
                  onClick={() => void checkInstanceDeletionFlow(row)}
                >
                  Check status
                </Button>
                {canContinue && (
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={row.busy}
                    onClick={() => void recoverInstanceDeletionFlow(row)}
                  >
                    {row.status === 'pending_restore' ? 'Restore instance' : 'Finish cleanup'}
                  </Button>
                )}
              </>
            }
          >
            <p>{statusLine(row)}</p>
            {row.error && <p class="cp-removal-error">{row.error}</p>}
          </Notice>
        );
      })}
    </section>
  );
}
