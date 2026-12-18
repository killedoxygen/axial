import type { JSX } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { WindowStrip } from '../app/shell/WindowControls';
import { AccentField } from '../settings/AccentEditor';
import { config } from '../settings/state';
import { errMessage } from '../app/toast';
import { Button } from '../ui/Atoms';
import { Logo } from '../ui/Logo';
import { leaveBehind } from '../ui/motion';
import { enterHome } from './arrival';
import { finishOnboarding, type Preferences } from './finish';
import { Identity } from './Identity';
import { useIdentity, type Choice } from './use-identity';
import { Next } from './Step';
import { Privacy } from './Privacy';
import { playAccent, playCue } from './feedback';
import { useScore } from './score';

type Step = 'welcome' | 'identity';

function Welcome(): JSX.Element {
  const panel = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const boot = document.querySelector('.cp-boot-logo')?.getBoundingClientRect();
    const mark = panel.current?.querySelector('.cp-mark')?.getBoundingClientRect();
    if (boot && mark) {
      const offset = boot.top + boot.height / 2 - mark.top - mark.height / 2;
      panel.current?.style.setProperty('--from-boot', `translateY(${offset}px) scale(${boot.width / mark.width})`);
    }
    return () => leaveBehind(panel.current);
  }, []);
  return (
    <div class="cp-ob-welcome" ref={panel}>
      <Logo size={88} />
      <div class="cp-ob-intro">
        <h1>Welcome to Axial</h1>
        <p class="cp-ob-lead">Choose your accent color.</p>
        <AccentField compact feedback={playAccent} />
        <Next label="Continue" />
      </div>
    </div>
  );
}

export function Onboarding(): JSX.Element {
  const [step, setStep] = useState<Step>('welcome');
  const [preferences, setPreferences] = useState<Preferences>(() => ({
    music: config.value?.music_enabled !== false,
    discord: config.value?.discord_rpc_enabled !== false,
    telemetry: config.value?.telemetry_enabled === true,
  }));
  const [saveState, setSaveState] = useState<'idle' | 'pending' | 'slow'>('idle');
  const saving = saveState !== 'idle';
  const [error, setError] = useState<string | null>(null);
  const overlay = useRef<HTMLDivElement>(null);
  const finishing = useRef(false);
  const form = useRef<HTMLFormElement>(null);
  const firstView = useRef(true);
  const identity = useIdentity(step === 'identity' && !saving, () => void finish({ kind: 'microsoft' }));
  const view = step === 'welcome' ? step : identity.view;
  useScore(preferences.music, view !== 'welcome');

  useLayoutEffect(() => {
    if (firstView.current) {
      firstView.current = false;
      return;
    }
    const target = view === 'offline' ? '.cp-ob-field input' : 'button[type=submit]';
    form.current?.querySelector<HTMLElement>(target)?.focus({ preventScroll: true });
  }, [view, error]);

  async function finish(choice: Choice): Promise<void> {
    if (finishing.current) return;
    finishing.current = true;
    setSaveState('pending');
    setError(null);
    // Lock immediately, but don't flash a spinner during a local save.
    const timer = window.setTimeout(() => setSaveState('slow'), 250);
    try {
      await finishOnboarding(choice, preferences);
    } catch (err: unknown) {
      setError(errMessage(err));
      setSaveState('idle');
      finishing.current = false;
      return;
    } finally {
      window.clearTimeout(timer);
    }
    enterHome(overlay.current);
  }

  const submit = (event: Event): void => {
    event.preventDefault();
    if (saving || (view !== 'welcome' && !identity.choice)) return;
    playCue('press');
    if (view === 'welcome') {
      setStep('identity');
    } else if (identity.choice) {
      void finish(identity.choice);
    }
  };

  return (
    <div class="cp-ob" data-step={step} ref={overlay}>
      <WindowStrip />
      <div class="cp-ob-music" inert={saving}>
        <Button
          variant="ghost"
          sound={false}
          title="Background music pauses when Minecraft starts."
          icon={preferences.music ? 'music' : 'music-off'}
          pressed={preferences.music}
          onClick={() => {
            playCue('tap');
            setPreferences({ ...preferences, music: !preferences.music });
          }}
        >
          Music {preferences.music ? 'on' : 'off'}
        </Button>
      </div>
      <form
        class="cp-ob-main"
        ref={form}
        onSubmit={submit}
        inert={saving}
        data-sound-silent="true"
        onClickCapture={(event) => {
          const button = event.target instanceof Element && event.target.closest('button');
          if (button && button.type === 'button' && !button.disabled && !button.dataset.soundSilent) playCue('tap');
        }}
      >
        <div class="cp-ob-layout">
          {view === 'welcome' ? (
            <Welcome />
          ) : (
            <Identity
              identity={identity}
              saving={saving}
              busy={saveState === 'slow'}
              error={error}
              onBack={() => {
                setError(null);
                setStep('welcome');
              }}
            >
              <Privacy preferences={preferences} onChange={setPreferences} disabled={saving || view === 'waiting'} />
            </Identity>
          )}
        </div>
      </form>
    </div>
  );
}
