import type { ComponentChildren, JSX } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { WindowStrip } from '../app/shell/WindowControls';
import { offers } from '../app/store';
import { useModpackFileImport } from '../create/modpack-file';
import { BEAT } from '../music/composition';
import { AccentField } from '../settings/AccentEditor';
import { config } from '../settings/state';
import { errMessage } from '../app/toast';
import { Button, Toggle } from '../ui/Atoms';
import { Logo } from '../ui/Logo';
import { leaveBehind } from '../ui/motion';
import { enterHome } from './arrival';
import { finishOnboarding, type Preferences } from './finish';
import { findLaunchers, firstGame, installPack, listVersions, startFirstGame, type FirstGame } from './first-game';
import { GameStep, loadPictures } from './Game';
import { Identity } from './Identity';
import { useIdentity, type Choice } from './use-identity';
import { Back, Next } from './Step';
import { playAccent, playCue } from './feedback';
import { useScore } from './score';

type Step = 'welcome' | 'identity' | 'game';

function Welcome({ hold, children }: { hold: number | null; children: ComponentChildren }): JSX.Element {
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
    <div
      class="cp-ob-welcome"
      ref={panel}
      data-begun={hold !== null}
      style={{ '--beat': `${BEAT}s`, '--rest': `${hold ?? 0}s` }}
    >
      <Logo size={88} />
      <h1>Welcome to Axial</h1>
      <div class="cp-ob-colors">
        <p class="cp-ob-lead">Choose your accent color.</p>
        <AccentField compact feedback={playAccent} />
      </div>
      <Next label="Continue" />
      {children}
    </div>
  );
}

export function Onboarding(): JSX.Element {
  const [step, setStep] = useState<Step>('welcome');
  const [preferences, setPreferences] = useState<Preferences>(() => ({
    music: config.value?.music_enabled !== false,
    telemetry: config.value?.telemetry_enabled === true,
  }));
  const [saveState, setSaveState] = useState<'idle' | 'pending' | 'slow'>('idle');
  const saving = saveState !== 'idle';
  const [error, setError] = useState<string | null>(null);
  const overlay = useRef<HTMLDivElement>(null);
  const finishing = useRef(false);
  const form = useRef<HTMLFormElement>(null);
  const firstView = useRef(true);
  const [player, setPlayer] = useState<Choice | null>(null);
  const [game, setGame] = useState<FirstGame | null>(null);
  const chooseGame = (choice: Choice | null): void => {
    setPlayer(choice);
    setGame(game ?? firstGame());
    setStep('game');
  };
  const identity = useIdentity(step === 'identity', () => chooseGame({ kind: 'microsoft' }));
  const file = useModpackFileImport(overlay, false, (pack) => void finish(() => installPack(pack)));
  const hold = useScore(preferences.music, step !== 'welcome');

  useLayoutEffect(() => {
    if (firstView.current) {
      firstView.current = false;
      return;
    }
    let target = 'button[type=submit]';
    if (step === 'game' && !error) target = '.cp-ob-pick > [aria-checked=true]';
    else if (step === 'identity' && identity.view === 'offline') target = '.cp-ob-field input';
    form.current?.querySelector<HTMLElement>(target)?.focus({ preventScroll: true });
  }, [step, identity.view, error]);

  async function finish(next?: () => void | Promise<void>): Promise<void> {
    if (finishing.current || !player) return;
    finishing.current = true;
    setSaveState('pending');
    setError(null);
    // Lock immediately, but don't flash a spinner during a local save.
    const timer = window.setTimeout(() => setSaveState('slow'), 250);
    try {
      await finishOnboarding(player, preferences);
      await next?.();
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
    if (saving || (step === 'identity' && !identity.choice)) return;
    playCue('press');
    if (step === 'welcome') {
      setStep('identity');
      loadPictures();
      listVersions();
      findLaunchers();
    } else if (step === 'identity') chooseGame(identity.choice);
    else if (game) void finish(() => startFirstGame(game));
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
        data-sound="none"
        onClickCapture={(event) => {
          const button = event.target instanceof Element && event.target.closest('button');
          if (button && button.type === 'button' && !button.disabled && button.dataset.sound !== 'none') playCue('tap');
        }}
      >
        <div class="cp-ob-layout">
          {step === 'welcome' ? (
            <Welcome hold={hold}>
              {offers.value.telemetry && (
                <label class="cp-ob-stats">
                  <Toggle
                    on={preferences.telemetry}
                    ariaLabel="Anonymous usage stats"
                    onChange={() => setPreferences({ ...preferences, telemetry: !preferences.telemetry })}
                  />
                  Anonymous usage stats
                </label>
              )}
            </Welcome>
          ) : step === 'identity' ? (
            <Identity identity={identity} onBack={() => setStep('welcome')} />
          ) : (
            game && (
              <>
                <GameStep
                  identity={identity}
                  game={game}
                  busy={saveState === 'slow'}
                  error={error ?? file.error}
                  onGame={(next) => {
                    setError(null);
                    setGame(next);
                  }}
                  onFile={file.pick}
                />
                {file.input}
                <Back onClick={() => setStep('identity')} />
                <div class="cp-ob-later">
                  <Button variant="ghost" onClick={() => void finish()}>
                    Not now
                  </Button>
                </div>
              </>
            )
          )}
        </div>
      </form>
    </div>
  );
}
