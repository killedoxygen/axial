import { keycap, largeCap, randomness, RATE, type Make } from '../app/foley';
import { Sound } from '../app/sound';

/** A soft rush of air with a low, diffuse tail as the frame opens. */
const rush: Make = () => {
  const out = new Float32Array(RATE * 2.8);
  const noise = randomness();
  let low = 0;
  let high = 0;
  for (let i = 0; i < out.length; i++) {
    const t = i / RATE;
    high += (noise() - high) * (0.055 + 0.12 * Math.exp(-(((t - 0.25) / 0.16) ** 2)));
    low += (high - low) * 0.025;
    const air = (high - low) * Math.exp(-t * 3.8) + low * Math.exp(-t * 2.3);
    out[i] =
      (1 - Math.exp(-t * t * 32)) *
      (air + Math.sin(2 * Math.PI * (69 * t + 6 * (1 - Math.exp(-t * 5)))) * 0.22 * Math.exp(-t * 3.8));
  }
  return out;
};

export function playKey(erasing: boolean): void {
  Sound.play(keycap, 0.024 + Math.random() * 0.006, (erasing ? 0.78 : 0.94) + Math.random() * 0.13);
}

let notched = 0;
/** The dial passing a choice. A quick turn keeps its ratchet without running the clicks together. */
export function playNotch(): void {
  const now = performance.now();
  if (now - notched < 40) return;
  notched = now;
  Sound.play(keycap, 0.02, 1.3);
}

export function playAccent(hue: number): void {
  Sound.play(largeCap, 0.057, 1.35 + hue / 460);
}

export function playCue(cue: 'press' | 'skin' | 'tap' | 'home'): void {
  switch (cue) {
    case 'skin':
      Sound.play(keycap, 0.055, 0.92);
      break;
    case 'tap':
      Sound.play(largeCap, 0.049, 1.27);
      break;
    case 'press':
      Sound.play(largeCap, 0.094);
      break;
    case 'home':
      Sound.play(rush, 0.077);
  }
}
