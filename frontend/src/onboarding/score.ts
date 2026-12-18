import { useEffect, useRef } from 'preact/hooks';
import { Sound } from '../app/sound';
import { Music, musicStateVersion } from '../music/music';

const frequency = (key: number): number => 440 * 2 ** ((key - 69) / 12);

// Open fifths under a four-note phrase. The upper voice enters after the welcome.
const bars = [
  [38, 45, 54, 64],
  [35, 42, 50, 69],
  [31, 38, 47, 66],
  [33, 40, 50, 62],
  [38, 45, 52, 64],
  [42, 49, 57, 73],
  [31, 38, 47, 69],
  [33, 40, 49, 64],
];

export function useScore(enabled: boolean, melody: boolean): void {
  const score = useRef({ enabled, melody });
  score.current = { enabled, melody };
  useEffect(() => {
    if (!enabled) return;
    Sound.activate();
    const context = Sound.ctx;
    if (!context) return;
    const master = context.createGain();
    const keys = context.createPeriodicWave(new Float32Array(6), Float32Array.of(0, 1, 0.32, 0.12, 0.055, 0.025));
    master.connect(context.destination);
    let bar = 0;
    let nextBar = 0;
    const play = (now = context.currentTime): void => {
      nextBar = now + 4.2;
      const chord = bars[bar++ % bars.length];
      for (const [i, key] of chord.entries()) {
        if (i === 3 && !score.current.melody) continue;
        const voice = context.createOscillator();
        const level = context.createGain();
        const time = now + [0, 0.12, 0.64, 1.9][i];
        voice.setPeriodicWave(keys);
        voice.frequency.value = frequency(key);
        const peak = [0.032, 0.022, 0.019, 0.014][i];
        level.gain.setValueAtTime(0.0001, time);
        level.gain.linearRampToValueAtTime(peak, time + (i < 2 ? 1.4 : 0.045));
        level.gain.exponentialRampToValueAtTime(peak * 0.48, time + (i < 2 ? 3.8 : 1.25));
        level.gain.exponentialRampToValueAtTime(0.0001, time + 7);
        voice.connect(level).connect(master);
        voice.start(time);
        voice.stop(time + 7);
      }
    };
    // A webview may hold audio until the first gesture. Don't queue bars against a stopped clock.
    let timer: number | undefined;
    const resume = (): void => Sound.activate();
    const schedule = (): void => {
      window.clearTimeout(timer);
      if (context.state !== 'running') return;
      if (nextBar <= context.currentTime) play();
      timer = window.setTimeout(schedule, (nextBar - context.currentTime) * 1000);
    };
    if (context.state !== 'running') {
      window.addEventListener('pointerdown', resume, { capture: true, once: true });
      window.addEventListener('keydown', resume, { capture: true, once: true });
    }
    context.addEventListener('statechange', schedule);
    schedule();
    return () => {
      context.removeEventListener('statechange', schedule);
      window.removeEventListener('pointerdown', resume, true);
      window.removeEventListener('keydown', resume, true);
      window.clearTimeout(timer);
      const now = context.currentTime;
      const mute = (): void => {
        const volume = master.gain.value;
        master.gain.cancelScheduledValues(context.currentTime);
        master.gain.setValueAtTime(volume, context.currentTime);
        master.gain.setTargetAtTime(0, context.currentTime, 0.035);
      };
      if (!score.current.enabled || context.state !== 'running') {
        mute();
        window.setTimeout(() => master.disconnect(), 250);
        return;
      }

      // Let the phrase cross the threshold into Home, even at the very end of a bar.
      if (nextBar - now < 2) play(Math.max(now, nextBar));
      master.gain.setValueAtTime(1, now + 1);
      master.gain.linearRampToValueAtTime(0, now + 4.6);
      const unsubscribe = musicStateVersion.subscribe(() => {
        if (!Music.enabled || !Music.volume) mute();
      });
      window.setTimeout(() => {
        unsubscribe();
        master.disconnect();
      }, 4700);
    };
  }, [enabled]);
}
