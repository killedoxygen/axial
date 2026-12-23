import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Sound } from '../app/sound';
import { cadence, instrument, opening, setupBar, sound } from '../music/composition';
import { perform } from '../music/score';

/** The arrival: it belongs to opening Home, so it plays with the interface sounds whether or not music is on. */
export function playCadence(): void {
  const context = Sound.ctx;
  if (!Sound.enabled || !context) return;
  const wave = instrument(context);
  for (const note of cadence) sound(context.destination, wave, note, context.currentTime);
}

/** Returns how the welcome screen says it has set off: the opening's notes are timed to its parts arriving. */
export function useScore(enabled: boolean, melody: boolean): () => void {
  const [begun, setBegun] = useState(false);
  const latest = useRef({ enabled, melody });
  latest.current = { enabled, melody };
  const bar = useRef(0);
  useLayoutEffect(() => {
    if (!enabled) return;
    // Woken before the first note is due, so the note doesn't wait for it.
    Sound.activate();
    if (!begun || !Sound.ctx) return;
    const playing = perform(() => {
      const at = bar.current++;
      return at === 0 ? opening : setupBar(at - 1, latest.current.melody);
    });
    const resume = (): void => Sound.activate();
    window.addEventListener('pointerdown', resume, { capture: true, once: true });
    window.addEventListener('keydown', resume, { capture: true, once: true });
    return () => {
      window.removeEventListener('pointerdown', resume, true);
      window.removeEventListener('keydown', resume, true);
      // Leaving for Home, the last bar rings out under the cadence. Turned off, it stops.
      playing.stop(latest.current.enabled ? 1.6 : 0.12);
    };
  }, [enabled, begun]);
  return () => setBegun(true);
}
