import type { JSX } from 'preact';
import { Button, Notice, Status } from '../../../ui/Atoms';
import type { LoadState } from '../resources';
import { resourceMutationState } from '../bulk-actions';

/** What is being done to the instance's files. It stands in a line that is there anyway, so nothing moves for it. */
export function PaneDoing({ instanceId }: { instanceId: string }): JSX.Element {
  const state = resourceMutationState(instanceId);
  return <span class="cp-pane-doing">{state.status === 'pending' && <Status busy>{state.label}</Status>}</span>;
}

/** Why something could not be done to the instance's files. */
export function PaneRefusal({ instanceId }: { instanceId: string }): JSX.Element | null {
  const state = resourceMutationState(instanceId);
  return state.status === 'error' ? <Notice tone="err" role="alert" title={state.error} /> : null;
}

/** A listing that has nothing to show yet, or was refused. */
export function ResourceStatus({
  state,
  noun = 'files',
  onRetry,
}: {
  state: LoadState<unknown>;
  noun?: string;
  onRetry: () => void;
}): JSX.Element | null {
  if (state.status === 'loading' && !state.data) {
    return (
      <Status busy late>
        Loading {noun}
      </Status>
    );
  }
  if (state.status === 'error') {
    return (
      <Notice
        tone="err"
        role="alert"
        title={state.error}
        actions={
          <Button variant="secondary" onClick={onRetry}>
            Try again
          </Button>
        }
      />
    );
  }
  return null;
}
