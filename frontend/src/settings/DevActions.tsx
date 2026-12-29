import type { JSX } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { navigate } from '../app/route';
import { errMessage, toast } from '../app/toast';
import { hasNativeDesktopRuntime, requestNativeAppReset } from '../platform/native';
import { Button } from '../ui/Atoms';

/** Only in a development profile. */
export function DevActions(): JSX.Element {
  const [resetting, setResetting] = useState(false);
  const resetInFlight = useRef(false);

  const resetLauncher = async (): Promise<void> => {
    if (resetInFlight.current) return;
    resetInFlight.current = true;
    try {
      const { showConfirm } = await import('../ui/Dialog');
      const confirmed = await showConfirm(
        'Delete this isolated development profile and its managed library, then restart? Other profiles, external libraries and saved Microsoft credentials are kept.',
        { title: 'Reset development profile', destructive: true, confirmText: 'Reset' },
      );
      if (!confirmed) {
        resetInFlight.current = false;
        return;
      }
      setResetting(true);
      if (!(await requestNativeAppReset())) throw new Error('desktop runtime unavailable');
      toast('Reset requested. Axial will close, finish cleanup, then restart.');
    } catch (err) {
      resetInFlight.current = false;
      setResetting(false);
      toast(`Reset could not complete: ${errMessage(err)}`, 'err');
    }
  };

  return (
    <div class="cp-setting-line">
      {__AXIAL_ENABLE_DEV_LAB__ && (
        <Button variant="secondary" onClick={() => navigate({ name: 'dev-lab' })}>
          Dev lab
        </Button>
      )}
      {hasNativeDesktopRuntime() && (
        <Button variant="danger" busy={resetting} disabled={resetting} onClick={() => void resetLauncher()}>
          Reset development profile
        </Button>
      )}
    </div>
  );
}
