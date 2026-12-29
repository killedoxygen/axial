import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { reloadApplication, saveConfigPatch } from './autosave';
import { hasNativeDesktopRuntime, requestNativeAppReset } from '../platform/native';
import { Button, Toggle } from '../ui/Atoms';
import { SettingRow, SettingsSection } from '../ui/SettingsSheet';
import { navigate } from '../app/route';
import { config } from './state';
import { devMode, offers } from '../app/store';
import { toast, errMessage } from '../app/toast';

export function AdvancedSettingsSection(): JSX.Element {
  const cfg = config.value;
  const isDev = devMode.value;
  const savedTelemetry = cfg?.telemetry_enabled === true;
  const [telemetryEnabled, setTelemetryEnabled] = useState(savedTelemetry);
  const [savingTelemetry, setSavingTelemetry] = useState(false);
  const [resetting, setResetting] = useState(false);
  const resetInFlight = useRef(false);

  useEffect(() => {
    setTelemetryEnabled(savedTelemetry);
  }, [savedTelemetry]);

  const toggleTelemetry = async (): Promise<void> => {
    if (savingTelemetry) return;
    const next = !telemetryEnabled;
    setTelemetryEnabled(next);
    setSavingTelemetry(true);
    try {
      await saveConfigPatch({ telemetry_enabled: next });
      toast('Saved');
    } catch (err) {
      setTelemetryEnabled(savedTelemetry);
      toast(`Could not save anonymous usage stats setting: ${errMessage(err)}`, 'err');
    } finally {
      setSavingTelemetry(false);
    }
  };

  const resetLauncher = async (): Promise<void> => {
    if (!devMode.value || !hasNativeDesktopRuntime()) return;
    if (resetInFlight.current) return;
    resetInFlight.current = true;
    try {
      const { showConfirm } = await import('../ui/Dialog');
      const confirmed = await showConfirm(
        'Delete this isolated development profile and its managed library, then restart? Other profiles, external libraries and saved Microsoft credentials are kept.',
        {
          destructive: true,
          confirmText: 'Reset',
        },
      );
      if (!confirmed) {
        resetInFlight.current = false;
        return;
      }

      setResetting(true);
      const requested = await requestNativeAppReset();
      if (!requested) throw new Error('desktop runtime unavailable');
      toast('Reset requested. Axial will close, finish cleanup, then restart.');
    } catch (err) {
      resetInFlight.current = false;
      setResetting(false);
      toast(`Reset could not complete: ${errMessage(err)}`, 'err');
    }
  };

  return (
    <SettingsSection>
      {offers.value.telemetry && (
        <SettingRow
          title="Anonymous usage stats"
          description="Shares anonymous usage and launch stats to improve Axial. Never includes names, files, or personal data."
          control={
            <Toggle on={telemetryEnabled} ariaLabel="Anonymous usage stats" onChange={() => void toggleTelemetry()} />
          }
        />
      )}
      <SettingRow
        title="Reload launcher"
        description="Restarts the interface if something looks stuck or out of date."
        control={
          <Button variant="secondary" onClick={() => void reloadApplication()}>
            Reload
          </Button>
        }
      />
      {__AXIAL_ENABLE_DEV_LAB__ && isDev && (
        <SettingRow
          title="Dev lab"
          description="Developer workbench: feature flags, live state inspector, and UI playgrounds."
          control={
            <Button variant="secondary" onClick={() => navigate({ name: 'dev-lab' })}>
              Open lab
            </Button>
          }
        />
      )}
      {isDev && hasNativeDesktopRuntime() && (
        <SettingRow
          title="Reset launcher"
          description="Stops active work and deletes this development profile and its managed library. Other profiles, external libraries and saved Microsoft system credentials are preserved."
          control={
            <Button variant="danger" busy={resetting} disabled={resetting} onClick={() => void resetLauncher()}>
              {resetting ? 'Resetting…' : 'Reset'}
            </Button>
          }
        />
      )}
    </SettingsSection>
  );
}
