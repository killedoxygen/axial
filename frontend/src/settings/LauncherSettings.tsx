import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { local, saveLocalState } from '../app/local-state';
import {
  SHORTCUTS,
  captureCombo,
  comboParts,
  effectiveCombos,
  eventComboParts,
  findConflict,
  setShortcutOverride,
  shortcutOverride,
  shortcutsVersion,
  type ShortcutId,
} from '../app/shortcuts';
import { Sound } from '../app/sound';
import { offers } from '../app/store';
import { toast } from '../app/toast';
import { Music, musicStateVersion } from '../music/music';
import { Keys } from '../ui/Atoms';
import { Field, Reset, Switch } from '../ui/Field';
import { Slider } from '../ui/Slider';
import { AccentField } from './AccentEditor';
import { saveConfigPatch, useAutoSave } from './autosave';
import { config } from './state';

function Sounds(): JSX.Element {
  musicStateVersion.value;
  const [on, setOn] = useState(local.sounds);
  return (
    <>
      <Switch
        name="Button sounds"
        on={on}
        onChange={() => {
          local.sounds = Sound.enabled = !on;
          setOn(!on);
          saveLocalState();
          if (!on) Sound.ui('affirm');
        }}
      />
      <div class="cp-music">
        <Switch name="Music" note="Stops while you play" on={Music.enabled} onChange={() => Music.toggle()} />
        {Music.enabled && (
          <>
            <Slider
              value={Music.volume}
              sound="volume"
              ariaLabel="Music volume"
              onChange={(value) => Music.setVolume(value)}
            />
            <output>{Music.volume}%</output>
          </>
        )}
      </div>
    </>
  );
}

function Sharing(): JSX.Element {
  const cfg = config.value;
  const { commit } = useAutoSave({ send: saveConfigPatch, errorLabel: 'this setting' });
  const { discord, telemetry } = offers.value;
  const isOnDiscord = cfg?.discord_rpc_enabled !== false;
  const sendsStats = cfg?.telemetry_enabled === true;
  return (
    <>
      {discord && (
        <Switch
          name="Discord activity"
          note="Friends see which version and loader you play"
          on={isOnDiscord}
          onChange={() => commit({ discord_rpc_enabled: !isOnDiscord, discord_rpc_onboarding_seen: true })}
        />
      )}
      {telemetry && (
        <Switch
          name="Anonymous usage stats"
          note="Never names, files or personal data"
          on={sendsStats}
          onChange={() => commit({ telemetry_enabled: !sendsStats })}
        />
      )}
    </>
  );
}

function Shortcuts(): JSX.Element {
  shortcutsVersion.value;
  const [recording, setRecording] = useState<ShortcutId | null>(null);
  const [held, setHeld] = useState<string[]>([]);

  useEffect(() => {
    if (!recording) return undefined;
    setHeld([]);
    const press = (event: KeyboardEvent): void => {
      event.preventDefault();
      event.stopPropagation();
      setHeld(eventComboParts(event));
      const combo = event.key !== 'Escape' && captureCombo(event);
      const conflict = combo && findConflict(recording, combo);
      if (conflict) toast(`"${conflict.label}" has these keys already`, 'err');
      else if (combo) setShortcutOverride(recording, combo);
      if (event.key === 'Escape' || (combo && !conflict)) setRecording(null);
    };
    const release = (event: KeyboardEvent): void => {
      event.preventDefault();
      event.stopPropagation();
      setHeld(eventComboParts(event, false));
    };
    const leave = (): void => setRecording(null);
    window.addEventListener('keydown', press, true);
    window.addEventListener('keyup', release, true);
    window.addEventListener('pointerdown', leave);
    return () => {
      window.removeEventListener('keydown', press, true);
      window.removeEventListener('keyup', release, true);
      window.removeEventListener('pointerdown', leave);
    };
  }, [recording]);

  return (
    <Field name="Shortcuts" wide>
      <div class="cp-shortcuts">
        {SHORTCUTS.filter((shortcut) => !shortcut.fixed).map((shortcut) => {
          const { id, label } = shortcut;
          return (
            <div key={id} class="cp-shortcut">
              <button
                type="button"
                class="cp-shortcut-keys"
                data-recording={recording === id || undefined}
                aria-label={`Change the keys for ${label}`}
                onPointerDown={(event) => event.stopPropagation()}
                onClick={() => setRecording(recording === id ? null : id)}
              >
                {recording !== id ? (
                  effectiveCombos(shortcut).map((combo) => (
                    <Keys key={comboParts(combo).join('+')} parts={comboParts(combo)} />
                  ))
                ) : held.length > 0 ? (
                  <Keys parts={held} />
                ) : (
                  'Press the new keys'
                )}
              </button>
              <span class="cp-shortcut-name">
                {label}
                {shortcutOverride(id) && <Reset what={label} onReset={() => setShortcutOverride(id, null)} />}
              </span>
            </div>
          );
        })}
      </div>
    </Field>
  );
}

/** How Axial looks and sounds, what it tells others, and its keys. */
export function LauncherSettings(): JSX.Element {
  return (
    <div class="cp-settings">
      <Field name="Color">
        <AccentField />
      </Field>
      <div class="cp-switches">
        <Sounds />
        <Sharing />
      </div>
      <Shortcuts />
    </div>
  );
}
