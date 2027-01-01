import type { JSX } from 'preact';
import { Button } from '../ui/Atoms';
import { canInstallUpdateInApp, openUpdateAction, updateAndRestart, updateFlow, updatePhase } from './updater';

/** Gets an update that is there to be had, here or from the release's page. */
export function UpdateButton({ full }: { full?: boolean }): JSX.Element {
  if (!canInstallUpdateInApp())
    return (
      <Button variant="primary" icon="globe" full={full} onClick={() => void openUpdateAction()}>
        Download update
      </Button>
    );
  return (
    <Button
      variant="primary"
      icon="refresh"
      full={full}
      disabled={!updateFlow.value.can_download}
      onClick={updateAndRestart}
    >
      {updatePhase() === 'failed' ? 'Try again' : 'Update and restart'}
    </Button>
  );
}
