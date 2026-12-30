/** What the launcher sounds like: keycaps and felt, touched or brushed. Nothing in here is tuned to a note. */

export const RATE = 24000;
/** Seconds until a touch is silent. */
const TOUCH = 0.13;

/** Renders the samples, at `RATE`. */
export type Make = () => Float32Array;

/** How a thing answers a touch: its edge, the grain of its surface, its body, and how fast it falls silent. */
type Material = readonly [edge: number, grain: number, body: number, damping: number];
/** The small caps of a keyboard. */
export const KEY: Material = [0.41, 1.02, 0.2, 266];
/** One large cap. */
export const CAP: Material = [0.15, 0.6, 0.37, 182];
/** Wood under felt. */
export const FELT: Material = [0.02, 0.42, 0.62, 230];

/** Felt that something slides over: when, for how long, how hard, and from how dark to how bright, in Hz. */
type Slide = readonly [at: number, seconds: number, strength: number, from: number, to: number];

export function randomness(): () => number {
  let seed = 41;
  return () => {
    seed = (Math.imul(seed, 1664525) + 1013904223) | 0;
    return seed / 0x80000000;
  };
}

function touch(
  out: Float32Array,
  noise: () => number,
  [edges, grains, bodies, damping]: Material,
  at: number,
  strength: number,
  size: number,
): void {
  const offset = Math.round(at * RATE);
  let felt = 0;
  for (let i = 0; i < RATE * TOUCH; i++) {
    const t = (i / RATE) * size;
    const phase = 2 * Math.PI * t;
    const sample = noise();
    felt += 0.41 * (sample - felt);
    const shell = Math.sin(phase * 356) * 0.42 + Math.sin(phase * 602) * 0.21 + Math.sin(phase * 917) * 0.15;
    const rim = (Math.sin(phase * 1757) + Math.sin(phase * 2121)) * 0.12;
    const edge = ((sample - felt) * edges + rim) * Math.exp(-t * 560);
    const grain = felt * grains * Math.exp(-t * 186);
    const body = Math.sin(phase * 178) * bodies * Math.exp(-t * 83);
    out[offset + i] += strength * (1 - Math.exp(-t * 5300)) * (shell * Math.exp(-t * damping) + body + edge + grain);
  }
}

function slide(out: Float32Array, noise: () => number, [at, seconds, strength, from, to]: Slide): void {
  const offset = Math.round(at * RATE);
  const length = Math.round(seconds * RATE);
  let rough = 0;
  let soft = 0;
  let dark = 0;
  for (let i = 0; i < length; i++) {
    const way = i / length;
    const height = (2 * Math.PI * from * (to / from) ** way) / RATE;
    rough += height * (noise() - rough);
    soft += height * (rough - soft);
    dark += height * 0.35 * (soft - dark);
    // It sets off quickly and slows down, as everything on the screen does.
    out[offset + i] += strength * Math.sin(Math.PI * way ** 0.6) ** 2 * (soft - dark);
  }
}

/** `touches` has three numbers for each: when, how hard, and how small the thing is that is touched. */
export function foley(of: Material, touches: readonly number[], way?: Slide): Make {
  return () => {
    const end = Math.max(touches[touches.length - 3] + TOUCH, way ? way[0] + way[1] : 0);
    const out = new Float32Array(Math.ceil(end * RATE) + 1);
    const noise = randomness();
    for (let i = 0; i < touches.length; i += 3) touch(out, noise, of, touches[i], touches[i + 1], touches[i + 2]);
    if (way) slide(out, noise, way);
    return out;
  };
}

// Pressed, on its lower stop, and the lighter return. The large one travels further.
export const keycap = foley(KEY, [0, 0.38, 1.85, 0.008, 0.84, 1.34, 0.012, 0.15, 0.93, 0.051, 0.32, 1.93]);
export const largeCap = foley(CAP, [0, 0.38, 1.23, 0.011, 0.84, 0.88, 0.018, 0.15, 0.63, 0.066, 0.32, 1.32]);
