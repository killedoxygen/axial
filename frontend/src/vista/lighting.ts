import { PRESET_HUES, wrapHue } from '../app/tokens';

// Each row is one ink in the five preset hues, in order around the wheel.
type Swatch = [nether: number, birch: number, obsidian: number, deepslate: number, end: number];
const { nether, birch, obsidian, deepslate, end } = PRESET_HUES;
const hues = [nether, birch, obsidian, deepslate, end, nether + 360];

const palette = {
  cloud: [0xffd793, 0xfff2b3, 0xfff2b0, 0xffeccc, 0xffe7be],
  silhouette: [0x24141d, 0x201e17, 0x0d2421, 0x0e1e2d, 0x15192f],
  mountainHaze: [0xc75d68, 0x72958a, 0x4d9e8d, 0x3486b2, 0x7767b1],
  snow: [0xffeabd, 0xfff9ce, 0xfff6dc, 0xfffbf1, 0xfff1d6],
  lake: [0xf78c79, 0xb7d48e, 0x63d9a8, 0x24c8de, 0x8a9feb],
  lakeGlint: [0xffb395, 0xffe9a6, 0xcce6b6, 0xa8f5f8, 0xffcda6],
  deepSea: [0x382453, 0x114a51, 0x064c4f, 0x0b3766, 0x212962],
  dusk: [0x842949, 0x755647, 0x33564f, 0x2d4d7b, 0x482d75],
  afterglow: [0xff895d, 0xffc15e, 0xffc581, 0xffb798, 0xff91a3],
  ash: [0x351326, 0x38222a, 0x24232b, 0x1d1c35, 0x25183c],
} satisfies Record<string, Swatch>;
export type Tone = keyof typeof palette;

const STRENGTH = 0.82;

/** Custom reds cross the 360° seam. */
export function lighting(hue: number) {
  const position = nether + wrapHue(hue - nether);
  const right = hues.findIndex((stop) => stop > position);
  const left = right - 1;
  const fraction = (position - hues[left]) / (hues[right] - hues[left]);
  return (rgb: number, tone: Tone, amount = 1): number => {
    const row = palette[tone];
    const a = row[left];
    const b = row[right % row.length];
    let result = 0;
    for (const shift of [16, 8, 0]) {
      const base = (rgb >> shift) & 255;
      const from = (a >> shift) & 255;
      const target = from + (((b >> shift) & 255) - from) * fraction;
      result |= Math.round(base + (target - base) * STRENGTH * amount) << shift;
    }
    return result;
  };
}
