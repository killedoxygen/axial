import { Sound } from '../app/sound';
import { homeBar, instrument, room, sound, BAR, type Note } from './composition';

/** What the music owner needs from a track, whether it is a file or the launcher's own piece. */
export type Player = Pick<HTMLAudioElement, 'volume' | 'paused' | 'play' | 'pause'>;

/** Notes are handed to the audio clock this early, so a slowed timer in a hidden window can't open a gap. */
const AHEAD = 1.5;

/** Plays a part bar after bar on the audio clock until it is stopped, from `after` seconds on. */
export function perform(part: () => readonly Note[], level = 1, after = 0) {
  Sound.activate();
  const context = Sound.ctx;
  if (!context) throw new Error('Audio is unavailable.');
  const out = context.createGain();
  out.gain.value = level;
  out.connect(context.destination);
  const into = room(context, out);
  const wave = instrument(context);
  let next = context.currentTime + after;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // A webview may hold audio until the first gesture. Don't queue bars against a stopped clock.
  const write = (): void => {
    clearTimeout(timer);
    if (context.state !== 'running') return;
    const now = context.currentTime;
    next = Math.max(next, now);
    while (next - now < AHEAD) {
      for (const note of part()) sound(into, wave, note, next);
      next += BAR;
    }
    timer = setTimeout(write, (next - now - AHEAD) * 1000);
  };
  context.addEventListener('statechange', write);
  write();
  return {
    level(value: number): void {
      out.gain.setTargetAtTime(value, context.currentTime, 0.02);
    },
    stop(seconds: number): void {
      context.removeEventListener('statechange', write);
      clearTimeout(timer);
      const now = context.currentTime;
      out.gain.cancelScheduledValues(now);
      out.gain.setValueAtTime(out.gain.value, now);
      out.gain.linearRampToValueAtTime(0, now + seconds);
      setTimeout(() => out.disconnect(), seconds * 1000 + 200);
    },
  };
}

// At 5%, where the volume starts out, Home is exactly as loud as onboarding. At 100% it matches the file tracks.
const loudness = (volume: number): number => (volume / 0.05) ** 0.8;

let volume = 0;
let bar = 0;
let playing: ReturnType<typeof perform> | null = null;

/** The part of the piece that plays from Home on. Paused, it keeps its place. */
export const piece: Player = {
  get volume() {
    return volume;
  },
  set volume(value: number) {
    volume = value;
    playing?.level(loudness(value));
  },
  get paused() {
    return !playing;
  },
  async play() {
    playing ??= perform(() => homeBar(bar++), loudness(volume));
  },
  pause() {
    playing?.stop(0.03);
    playing = null;
  },
};
