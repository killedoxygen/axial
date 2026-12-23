/** The launcher's one piece of music: an opening the welcome screen plays, a first part for setting up, the chord
 *  that opens Home, and a longer part that carries on from there. Only notes and an instrument; `score.ts` keeps time. */

export const BAR = 4.2;
/** The step the opening is counted in: a third of a quarter of a bar. */
export const BEAT = BAR / 12;

export interface Note {
  /** MIDI key. */
  key: number;
  /** Seconds into the bar. */
  at: number;
  peak: number;
  attack: number;
  /** Seconds until the note has fallen to about half its peak. */
  hold: number;
  end: number;
  /** -1 left to 1 right. */
  pan?: number;
}

const pad = (key: number, at: number, peak: number, pan = 0): Note => ({
  key,
  at,
  peak,
  attack: 1.4,
  hold: 3.8,
  end: 7,
  pan,
});
const pluck = (key: number, at: number, peak: number, pan = 0): Note => ({
  key,
  at,
  peak,
  attack: 0.045,
  hold: 1.25,
  end: 7,
  pan,
});

/** The welcome in five beats: the first note swells while the mascot travels, then it lands, title, colors, Continue. */
export const opening: readonly Note[] = [
  { key: 38, at: 0, peak: 0.034, attack: BEAT, hold: 3.6, end: 7 },
  { key: 45, at: BEAT, peak: 0.028, attack: 0.045, hold: 2.4, end: 7 },
  { key: 54, at: 2 * BEAT, peak: 0.021, attack: 0.045, hold: 1.6, end: 7, pan: -0.15 },
  { key: 57, at: 3 * BEAT, peak: 0.017, attack: 0.045, hold: 1.4, end: 7, pan: 0.15 },
  { key: 64, at: 4 * BEAT, peak: 0.014, attack: 0.045, hold: 1.4, end: 7 },
];

// Open fifths under a four-note phrase. The upper voice enters after the welcome.
const setup = [
  [38, 45, 54, 64],
  [35, 42, 50, 69],
  [31, 38, 47, 66],
  [33, 40, 50, 62],
  [38, 45, 52, 64],
  [42, 49, 57, 73],
  [31, 38, 47, 69],
  [33, 40, 49, 64],
];

export function setupBar(bar: number, melody: boolean): Note[] {
  const [low, fifth, inner, upper] = setup[bar % setup.length];
  const notes = [pad(low, 0, 0.032), pad(fifth, 0.12, 0.022), pluck(inner, 0.64, 0.019)];
  if (melody) notes.push(pluck(upper, 1.9, 0.014));
  return notes;
}

/** Seconds between the chord's notes, and between the parts of Home they bring in. */
export const STRUM = 0.09;

/** The D major the bars keep circling, opened across the whole range as Home appears, a part of it to a note. */
export const cadence: readonly Note[] = [38, 50, 57, 62, 66, 74].map((key, i) => ({
  key,
  at: i * STRUM,
  peak: [0.04, 0.026, 0.022, 0.02, 0.018, 0.012][i],
  attack: 0.05,
  // Leave the middle D and A ringing as the first bass note of Home comes in.
  hold: i === 1 || i === 2 ? 3.8 : 1.8,
  end: 8,
}));

// Four voices, low to high. Repeated keys within a phrase are tied.
type Answer = readonly [key: number, at: number];
type Harmony = readonly [bass: number, tenor: number, alto: number, soprano: number, answer?: Answer];
type Phrase = readonly [Harmony, Harmony, Harmony, Harmony];

const returns: Phrase[] = [
  [
    [38, 45, 52, 57],
    [35, 42, 50, 57, [66, 2.68]],
    [31, 38, 47, 54, [64, 1.45]],
    [33, 40, 50, 57, [62, 0.38]],
  ],
  [
    [38, 45, 54, 62],
    [42, 50, 57, 62],
    [43, 50, 55, 59, [57, 2.55]],
    [35, 42, 50, 57],
  ],
  [
    [35, 42, 50, 57, [62, 1.95]],
    [37, 45, 52, 57, [61, 0.78]],
    [38, 45, 52, 57],
    [38, 45, 54, 59],
  ],
  [
    [38, 45, 54, 57],
    [40, 49, 52, 57, [64, 2.25]],
    [42, 50, 54, 57, [62, 1.38]],
    [43, 50, 55, 59],
  ],
];

const departures: Phrase[] = [
  [
    [42, 50, 54, 57],
    [43, 50, 54, 57, [62, 2.1]],
    [40, 47, 50, 55, [59, 1.21]],
    [33, 40, 49, 57],
  ],
  [
    [40, 47, 54, 62],
    [40, 47, 55, 62],
    [38, 45, 54, 59, [66, 0.72]],
    [33, 40, 50, 57, [64, 2.12]],
  ],
  [
    [31, 38, 47, 57, [59, 2.95]],
    [42, 50, 54, 57],
    [40, 47, 50, 55],
    [31, 38, 47, 54, [62, 2.37]],
  ],
  [
    [31, 38, 47, 52],
    [31, 38, 50, 54, [59, 1.68]],
    [33, 45, 50, 54, [57, 0.58]],
    [33, 40, 49, 52],
  ],
];

export function homeBar(bar: number): Note[] {
  // Walk the two sets at different rates so the same four bars lead to different places.
  const verse = Math.floor(bar / 8);
  const phrase =
    bar % 8 < 4
      ? returns[Math.floor(verse * Math.SQRT2) % returns.length]
      : departures[Math.floor(verse * Math.sqrt(3)) % departures.length];
  const index = bar % 4;
  const chord = phrase[index];
  const notes: Note[] = [];
  const play = (part: 0 | 1 | 2 | 3, at: number, peak: number, attack: number, hold: number, pan: number) => {
    const key = chord[part];
    if (phrase[index - 1]?.[part] === key) return;
    let last = index;
    while (phrase[last + 1]?.[part] === key) last++;
    const extension = (last - index) * BAR;
    notes.push({ key, at, peak, attack, hold: hold + extension, end: 7 + extension, pan });
  };

  // Let the inner voices trade the lead while the bass moves more slowly.
  const swell = Math.sin(bar * 0.71);
  const drift = Math.sin(bar * 1.39);
  const bassAt = 0.39 - 0.39 * Math.cos(bar * 1.39);
  play(0, bassAt, 0.028 + 0.002 * swell, 1.28 + 0.56 * swell, 3.49 - 0.29 * drift, 0);
  play(1, 0.76 - 0.74 * swell, 0.02, 1.57 - 0.38 * drift, 3.38 + 0.74 * swell, -0.18);
  play(2, 1.08 + 0.96 * drift, 0.0165 + 0.002 * swell, 0.16 + 0.09 * swell, 1.92, 0.25);
  play(3, 1.21 - 1.08 * drift, 0.011, 1.16 - 0.7 * swell, 2.51, -0.3);

  const answer = chord[4];
  const breath = Math.cos(Math.floor(bar / 4) * 1.69);
  if (answer && breath > -0.65) {
    const [key, at] = answer;
    notes.push({
      key,
      at: at + 0.32 * swell,
      peak: 0.0095 + 0.0015 * breath,
      attack: 0.125 - 0.04 * breath,
      hold: 1.4,
      end: 6.8,
      pan: 0.36,
    });
  }
  return notes;
}

/** Two dim, uneven reflections. Leave the low register out of the feedback. */
export function room(context: BaseAudioContext, out: AudioNode): AudioNode {
  const input = context.createGain();
  const lowCut = context.createBiquadFilter();
  const dim = context.createBiquadFilter();
  lowCut.type = 'highpass';
  lowCut.frequency.value = 140;
  lowCut.Q.value = -3;
  dim.frequency.value = 780;
  dim.Q.value = -3;
  input.connect(out);
  input.connect(lowCut).connect(dim);
  const reflection = (seconds: number, gain: number, pan: number) => {
    const delay = context.createDelay(1);
    const wet = context.createGain();
    const place = context.createStereoPanner();
    delay.delayTime.value = seconds;
    wet.gain.value = gain;
    place.pan.value = pan;
    dim.connect(delay).connect(wet).connect(place).connect(out);
    wet.connect(lowCut);
  };
  reflection(0.163, 0.18, -0.66);
  reflection(0.37, 0.16, 0.66);
  return input;
}

export function instrument(context: BaseAudioContext): PeriodicWave {
  return context.createPeriodicWave(new Float32Array(6), Float32Array.of(0, 1, 0.32, 0.105, 0.038, 0.015));
}

/** Plays one note into `out`; `start` is where its bar begins on the audio clock. */
export function sound(out: AudioNode, wave: PeriodicWave, note: Note, start: number): void {
  const { context } = out;
  const time = start + note.at;
  const voice = context.createOscillator();
  const level = context.createGain();
  voice.setPeriodicWave(wave);
  voice.frequency.value = 440 * 2 ** ((note.key - 69) / 12);
  level.gain.setValueAtTime(0, time);
  level.gain.linearRampToValueAtTime(note.peak, time + note.attack);
  // Let a tied note recede under the next chord.
  if (note.hold > BAR) level.gain.exponentialRampToValueAtTime(note.peak * 0.71, time + note.attack + 1.3);
  level.gain.exponentialRampToValueAtTime(note.peak * 0.48, time + note.hold);
  level.gain.exponentialRampToValueAtTime(0.0001, time + note.end - 0.04);
  level.gain.linearRampToValueAtTime(0, time + note.end);
  if (note.pan) {
    const place = context.createStereoPanner();
    place.pan.value = note.pan;
    voice.connect(level).connect(place).connect(out);
  } else voice.connect(level).connect(out);
  voice.start(time);
  voice.stop(time + note.end);
}
