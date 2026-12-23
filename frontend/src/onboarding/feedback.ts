import { Sound } from '../app/sound';

type SoundName = 'key' | 'press' | 'home';
const sounds: Partial<Record<SoundName, AudioBuffer>> = {};

// A damped keycap, its lower stop and the lighter return. The larger switch has a longer travel.
function render(context: AudioContext, name: SoundName): AudioBuffer {
  const rate = 24000;
  const home = name === 'home';
  const key = name === 'key';
  const buffer = context.createBuffer(1, rate * (home ? 2.8 : 0.24), rate);
  const out = buffer.getChannelData(0);
  let seed = 41;
  const noise = (): number => {
    seed = (Math.imul(seed, 1664525) + 1013904223) | 0;
    return seed / 0x80000000;
  };
  const contact = (start: number, strength: number, pitch: number): void => {
    const offset = Math.round(start * rate);
    let felt = 0;
    for (let i = 0; i < rate * 0.13; i++) {
      const t = (i / rate) * pitch;
      const phase = 2 * Math.PI * t;
      const sample = noise();
      felt += 0.41 * (sample - felt);
      const shell = Math.sin(phase * 356) * 0.42 + Math.sin(phase * 602) * 0.21 + Math.sin(phase * 917) * 0.15;
      const rim = (Math.sin(phase * 1757) + Math.sin(phase * 2121)) * 0.12;
      const edge = ((sample - felt) * (key ? 0.41 : 0.15) + rim) * Math.exp(-t * 560);
      const grain = felt * (key ? 1.02 : 0.6) * Math.exp(-t * 186);
      const body = Math.sin(phase * 178) * (key ? 0.2 : 0.37) * Math.exp(-t * 83);
      out[offset + i] +=
        strength * (1 - Math.exp(-t * 5300)) * (shell * Math.exp(-t * (key ? 266 : 182)) + body + edge + grain);
    }
  };

  if (home) {
    // A soft rush of air with a low, diffuse tail as the frame opens.
    let low = 0;
    let high = 0;
    for (let i = 0; i < out.length; i++) {
      const t = i / rate;
      high += (noise() - high) * (0.055 + 0.12 * Math.exp(-(((t - 0.25) / 0.16) ** 2)));
      low += (high - low) * 0.025;
      const air = (high - low) * Math.exp(-t * 3.8) + low * Math.exp(-t * 2.3);
      out[i] =
        (1 - Math.exp(-t * t * 32)) *
        (air + Math.sin(2 * Math.PI * (69 * t + 6 * (1 - Math.exp(-t * 5)))) * 0.22 * Math.exp(-t * 3.8));
    }
  } else {
    contact(0, 0.38, key ? 1.85 : 1.23);
    contact(key ? 0.008 : 0.011, 0.84, key ? 1.34 : 0.88);
    contact(key ? 0.012 : 0.018, 0.15, key ? 0.93 : 0.63);
    contact(key ? 0.051 : 0.066, 0.32, key ? 1.93 : 1.32);
  }
  return buffer;
}

function play(name: SoundName, volume: number, playbackRate = 1): void {
  if (!Sound.enabled) return;
  Sound.activate();
  if (!Sound.ctx) return;
  const buffer = (sounds[name] ??= render(Sound.ctx, name));
  Sound.playBuffer(buffer, { volume, playbackRate });
}

export function playKey(erasing: boolean): void {
  play('key', 0.024 + Math.random() * 0.006, (erasing ? 0.78 : 0.94) + Math.random() * 0.13);
}

let notched = 0;
/** The dial passing a choice. A quick turn keeps its ratchet without running the clicks together. */
export function playNotch(): void {
  const now = performance.now();
  if (now - notched < 40) return;
  notched = now;
  play('key', 0.02, 1.3);
}

export function playAccent(hue: number): void {
  play('press', 0.057, 1.35 + hue / 460);
}

export function playCue(cue: 'press' | 'skin' | 'tap' | 'home'): void {
  switch (cue) {
    case 'skin':
      return play('key', 0.055, 0.92);
    case 'tap':
      return play('press', 0.049, 1.27);
    case 'press':
      return play('press', 0.094);
    case 'home':
      return play('home', 0.077);
  }
}
