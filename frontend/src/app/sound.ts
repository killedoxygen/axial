import { launchSessions } from '../launch/state';
import { local, saveLocalState } from './local-state';
import { CAP, FELT, foley, KEY, keycap, largeCap, RATE, type Make } from './foley';

interface Sounding {
  make: Make;
  volume: number;
  /** Faster is smaller and higher. */
  rate?: number;
  /** It comes of something else, and is left out while that still sounds and matters more. */
  follows?: true;
}

/**
 * What each kind of part sounds like. A part names its kind as `data-sound`; what happens by itself asks `Sound.ui`.
 * Two never sound at once: this list is in the order of what matters, and the one further up is heard.
 */
const kinds = {
  /** A game broke down. */
  crash: { make: foley(CAP, [0, 1, 0.82, 0.01, 0.5, 0.62, 0.19, 0.25, 0.9]), volume: 0.074 },
  /** An entry that can't be, or something that failed. */
  wrong: {
    make: foley(FELT, [0, 0.9, 1.02, 0.105, 0.75, 0.96]),
    volume: 0.06,
  },
  /** The game is there. */
  ready: { make: foley(CAP, [0, 0.4, 1.2, 0.13, 0.95, 0.88, 0.143, 0.35, 0.68, 0.24, 0.2, 1.2]), volume: 0.072 },
  play: {
    make: foley(CAP, [0, 0.4, 1.05, 0.014, 0.95, 0.66, 0.024, 0.5, 0.5, 0.104, 0.36, 1.02]),
    volume: 0.1,
  },
  /** Something long is finished, such as an installation. */
  done: {
    make: foley(CAP, [0, 0.35, 1.25, 0.12, 0.85, 0.96, 0.138, 0.3, 0.66], [0.004, 0.13, 0.7, 330, 760]),
    volume: 0.057,
    follows: true,
  },
  /** A dialog or the palette opens; `fall` is for when it closes. */
  rise: { make: foley(CAP, [0, 0.62, 0.92, 0.085, 0.5, 1.3], [0.01, 0.12, 0.2, 260, 700]), volume: 0.052 },
  danger: { make: foley(CAP, [0, 0.35, 1.02, 0.013, 1, 0.7, 0.03, 0.4, 0.5, 0.1, 0.2, 0.86]), volume: 0.07 },
  tile: {
    make: foley(CAP, [0, 0.3, 1.3, 0.012, 0.85, 1.02, 0.082, 0.24, 1.5], [0.012, 0.1, 0.52, 420, 900]),
    volume: 0.051,
  },
  main: { make: largeCap, volume: 0.075, rate: 1.04 },
  /** To another page, and back. */
  go: {
    make: foley(KEY, [0, 0.35, 1.1, 0.075, 0.9, 1.6], [0.005, 0.085, 0.45, 500, 1400]),
    volume: 0.046,
    follows: true,
  },
  back: { make: foley(FELT, [0, 0.35, 1.35, 0.085, 1, 0.78]), volume: 0.046, follows: true },
  on: {
    make: foley(CAP, [0, 0.35, 1.2, 0.036, 0.85, 1.22, 0.05, 0.2, 1.8]),
    volume: 0.053,
  },
  off: {
    make: foley(CAP, [0, 0.6, 1.22, 0.034, 0.55, 0.9]),
    volume: 0.048,
  },
  check: {
    make: foley(KEY, [0, 0.3, 1.6, 0.024, 0.8, 1.2], [0, 0.035, 0.5, 900, 1600]),
    volume: 0.034,
  },
  uncheck: { make: foley(CAP, [0, 0.7, 1.05, 0.03, 0.2, 0.9]), volume: 0.034 },
  copy: {
    make: foley(KEY, [0, 0.6, 1.3, 0.075, 0.85, 1.08]),
    volume: 0.03,
  },
  /** Picked up, and let go where it belongs. */
  lift: { make: foley(KEY, [0, 0.8, 1.35], [0.004, 0.16, 1, 400, 1500]), volume: 0.045 },
  drop: {
    make: foley(FELT, [0, 0.3, 1.4, 0.006, 1, 0.92, 0.088, 0.3, 1.15]),
    volume: 0.063,
  },
  /** One entry of a menu or a list. */
  choose: {
    make: foley(KEY, [0, 0.3, 1.4, 0.009, 0.9, 0.98, 0.045, 0.22, 1.5]),
    volume: 0.036,
  },
  fall: { make: foley(CAP, [0, 0.4, 1.45, 0.06, 0.6, 1.04]), volume: 0.044, follows: true },
  /** The next of several: a picture, a skin, a track. */
  flip: { make: keycap, volume: 0.039, rate: 0.92 },
  key: { make: keycap, volume: 0.02 },
  erase: { make: keycap, volume: 0.019, rate: 0.84 },
  open: {
    make: foley(KEY, [0, 0.6, 1.3, 0.055, 0.22, 1.9], [0.006, 0.085, 0.49, 500, 1300]),
    volume: 0.036,
  },
  close: {
    make: foley(KEY, [0, 0.3, 1.5, 0.05, 0.5, 1.08], [0.002, 0.07, 0.45, 1200, 480]),
    volume: 0.031,
    follows: true,
  },
  tab: {
    make: foley(KEY, [0, 0.7, 1.25, 0.07, 0.3, 1.6], [0.008, 0.08, 0.38, 600, 1100]),
    volume: 0.034,
  },
  press: { make: largeCap, volume: 0.047, rate: 1.27 },
  quiet: { make: keycap, volume: 0.028, rate: 0.84 },
  /** A slider at its end, and on its way. */
  stop: {
    make: foley(CAP, [0, 0.8, 1.2, 0.02, 0.25, 1.6]),
    volume: 0.039,
  },
  notch: { make: foley(FELT, [0, 0.8, 1.35]), volume: 0.019 },
  /** Through a list with the arrow keys. */
  step: { make: foley(KEY, [0, 0.7, 1.5]), volume: 0.02 },
  message: { make: foley(CAP, [0, 0.75, 1.5, 0.17, 1, 1.22]), volume: 0.06, follows: true },
} satisfies Record<string, Sounding>;

export type SoundKind = keyof typeof kinds;

/** The most important first. */
export const soundKinds = Object.keys(kinds) as SoundKind[];
const buffers = new Map<Make, AudioBuffer>();

/** The same sound comes back this late at the earliest, in milliseconds, and quieter while it repeats this fast. */
const GAP = 60;
const REPEATS = 140;

const mattersMore = (one: SoundKind, other: SoundKind): boolean => soundKinds.indexOf(one) < soundKinds.indexOf(other);

let asked: SoundKind | null = null;
let last: { kind: SoundKind; at: number; until: number; cut?: () => void } | null = null;

/** A game in front of the launcher is not talked over. */
function isBehindGame(): boolean {
  return Object.values(launchSessions.value).some((session) => session.view_model.playing) && !document.hasFocus();
}

function sound(kind: SoundKind): void {
  const { make, volume, rate = 1, follows }: Sounding = kinds[kind];
  const now = performance.now();
  const since = last?.kind === kind ? now - last.at : Infinity;
  if (since < GAP || (follows && last && now < last.until && mattersMore(last.kind, kind))) return;
  last?.cut?.();
  // Vary it a little, so that repeated sounds don't seem mechanical.
  const strength = volume * (0.88 + Math.random() * 0.24) * (since < REPEATS ? 0.7 : 1);
  const played = Sound.play(make, strength, rate * (0.96 + Math.random() * 0.08));
  // Its last third only fades away.
  last = { kind, at: now, until: now + (played?.seconds ?? 0) * 600, cut: played?.cut };
}

export const Sound = {
  ctx: null as AudioContext | null,
  /** Until the saved choice is known. */
  enabled: false,
  /** Gets the audio going. A webview may hold it until the first gesture. */
  activate(): void {
    try {
      this.ctx ??= new AudioContext();
      if (this.ctx.state !== 'running') void this.ctx.resume().catch(() => {});
    } catch {}
  },
  play(make: Make, volume: number, rate = 1): { seconds: number; cut: () => void } | undefined {
    if (!this.enabled) return undefined;
    this.activate();
    const { ctx } = this;
    if (!ctx) return undefined;
    let buffer = buffers.get(make);
    if (!buffer) {
      const samples = make();
      buffer = ctx.createBuffer(1, samples.length, RATE);
      buffer.getChannelData(0).set(samples);
      buffers.set(make, buffer);
    }
    const source = ctx.createBufferSource();
    const gain = ctx.createGain();
    source.buffer = buffer;
    source.playbackRate.value = rate;
    gain.gain.value = volume;
    source.connect(gain).connect(ctx.destination);
    const now = performance.now();
    if (ctx.state === 'running') source.start();
    // A moment that has passed is not made up for.
    else
      void ctx
        .resume()
        .then(() => performance.now() - now < 300 && source.start())
        .catch(() => {});
    return { seconds: buffer.duration / rate, cut: () => gain.gain.setTargetAtTime(0, ctx.currentTime, 0.006) };
  },
  /** The most important of all that is asked for at one moment, such as a button and the menu it opens. */
  ui(kind: SoundKind): void {
    if (isBehindGame()) return;
    if (asked) {
      if (mattersMore(kind, asked)) asked = kind;
      return;
    }
    asked = kind;
    setTimeout(() => {
      const most = asked!;
      asked = null;
      if (this.enabled) sound(most);
    });
  },
};

export function setButtonSounds(on: boolean): void {
  local.sounds = Sound.enabled = on;
  saveLocalState();
}

/** Every part that is pressed and every field that is typed in. `data-sound="none"` keeps all inside it silent. */
export function bindSounds(): void {
  const kindOf = (target: EventTarget | null, parts: string): SoundKind | 'none' | '' | undefined => {
    const part = target instanceof Element ? target.closest<HTMLElement>(parts) : null;
    if (!part || part.matches(':disabled') || part.closest('[data-sound="none"]')) return 'none';
    return part.dataset.sound as SoundKind | undefined;
  };
  // Before the part does its work, so what is asked for is the sound of the state it leaves.
  document.addEventListener(
    'click',
    ({ target }) => {
      const kind = kindOf(target, 'button, a[href], [role="button"], [data-sound]');
      if (kind !== 'none') Sound.ui(kind || 'press');
    },
    true,
  );
  document.addEventListener('input', (event) => {
    const { target, inputType, isComposing } = event as InputEvent;
    // A slider and a file have no kind of input.
    if (!inputType || isComposing || kindOf(target, 'input, textarea') === 'none') return;
    Sound.ui(inputType.startsWith('delete') ? 'erase' : 'key');
  });
  document.addEventListener('copy', () => Sound.ui('copy'));
}
