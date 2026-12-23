import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Sound } from '../app/sound';
import { bootCleared } from '../app/store';
import { cadence, instrument, opening, setupBar, sound } from '../music/composition';
import { perform } from '../music/score';

/** A part that starts to enter now is there for the eye this many seconds on: half faded in, and on the screen. */
const SEEN = 0.07;
/** A note that starts now is there for the ear this many seconds on: halfway up its attack. */
const HEARD = 0.022;

/** How long after the picture its note has to start for both to arrive as one. Negative when the way to the speakers,
 *  a wireless one above all, takes so long that the note must go first. */
const lag = (context: AudioContext): number => SEEN - HEARD - (context.baseLatency || 0) - (context.outputLatency || 0);

/** The arrival: it belongs to opening Home, so it plays with the interface sounds whether or not music is on.
 *  Home starts to appear `after` seconds from now. */
export function playCadence(after: number): void {
  const context = Sound.ctx;
  if (!Sound.enabled || !context) return;
  const wave = instrument(context);
  const start = context.currentTime + Math.max(0, after + lag(context));
  for (const note of cadence) sound(context.destination, wave, note, start);
}

/** The boot screen's mascot rests this long before it sets off as the welcome's. */
const REST = 0.13;
/** Music that takes longer than this to start isn't waited for. It joins in after the opening. */
const PATIENCE = 600;

/** Runs the music, and says how many seconds the welcome holds still before its first beat. Null: not begun. */
export function useScore(enabled: boolean, melody: boolean): number | null {
  const [hold, setHold] = useState<{ welcome: number; music: number } | null>(null);
  const latest = useRef({ enabled, melody });
  latest.current = { enabled, melody };
  const bar = useRef(0);
  const cleared = bootCleared.value;

  useLayoutEffect(() => {
    if (enabled) Sound.activate();
    if (hold || !cleared) return;
    const context = enabled ? Sound.ctx : null;
    let frame = 0;
    // From inside a frame, both clocks start on the same instant.
    const begin = (): void => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const playing = context?.state === 'running';
        const late = playing ? lag(context) : 0;
        bar.current = playing ? 0 : 1;
        setHold({ welcome: REST + Math.max(0, -late), music: REST + Math.max(0, late) });
      });
    };
    if (!context || context.state === 'running') begin();
    const timer = window.setTimeout(begin, PATIENCE);
    context?.addEventListener('statechange', begin);
    return () => {
      cancelAnimationFrame(frame);
      clearTimeout(timer);
      context?.removeEventListener('statechange', begin);
    };
  }, [enabled, cleared, hold]);

  useLayoutEffect(() => {
    if (!enabled || !hold || !Sound.ctx) return;
    const playing = perform(
      () => {
        const at = bar.current++;
        return at === 0 ? opening : setupBar(at - 1, latest.current.melody);
      },
      1,
      bar.current === 0 ? hold.music : 0,
    );
    const resume = (): void => Sound.activate();
    window.addEventListener('pointerdown', resume, { capture: true, once: true });
    window.addEventListener('keydown', resume, { capture: true, once: true });
    return () => {
      window.removeEventListener('pointerdown', resume, true);
      window.removeEventListener('keydown', resume, true);
      // Leaving for Home, the last bar rings out under the cadence. Turned off, it stops.
      playing.stop(latest.current.enabled ? 1.6 : 0.12);
    };
  }, [enabled, hold]);

  return hold && hold.welcome;
}
