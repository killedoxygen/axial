import { lighting, type Tone } from './lighting';

type Ink = string | CanvasGradient;

// Shadow, midtone and highlight inks for successive visits to a landscape.
const LIGHT = [
  [0x14182f, 0x8062ac, 0xffd9a8],
  [0x102034, 0x208484, 0xffe491],
  [0x23172e, 0xd95639, 0xffefb5],
  [0x101a39, 0x375994, 0xaffeec],
  [0x301c45, 0xd56093, 0xffdeb7],
  [0x191625, 0xb67239, 0xfffac3],
  [0x1d1b32, 0x67854e, 0xecffc4],
];

const CLOUDS = [
  'M0 0h34v-6h23v-9h12v-8h57v7h16v6h31v5h28v5Z M149 4h73v3h-73Z',
  'M0 0v-4h39v-7h27v-5h53v-8h33v9h15v6h29v5h38v4Z M-19 6h98v3h-98Z',
  'M0 0h16v-6h24v-10h18v-14h28v7h19v10h38v8h41v5Z M101 5h51v3h-51Z',
];
const CIRRUS = [
  'M0 0l67-5 41-10 89 9 31 6-84-2-29 3Z M80 6l51-2 17 3-32 1Z',
  'M0 0l32-6 34-1 48-12 30 9 51 3 35 7-75-3-31 4Z M46-14l35-6 14 2Z',
];

/** All plates use the same coordinates. (0, 0) is the top of the print over the landmark. */
export class Print {
  private daylight?: { sky: CanvasGradient; sun: string; x: number; y: number; size: number };

  private readonly colors = new Map<string, string>();
  private readonly inks?: number[];
  private readonly mix?: ReturnType<typeof lighting>;

  constructor(
    private readonly ctx: CanvasRenderingContext2D,
    private seed: number,
    hue?: number,
    edition = 0,
  ) {
    const mix = hue === undefined ? undefined : lighting(hue);
    if (edition) {
      // Additional editions already use three inks. Light those once, keeping the
      // original value of every mark for the separation into shadow, midtone and paper.
      const [shadow, mid, paper] = LIGHT[(edition - 1) % LIGHT.length];
      this.inks = mix
        ? [mix(shadow, 'silhouette'), mix(mid, 'ridge', 0.32), mix(paper, 'cloud', 0.3)]
        : [shadow, mid, paper];
    } else {
      this.mix = mix;
    }
  }

  tint(color: string, tone: Tone, amount = 1): string {
    if (!this.mix) return color;
    const rgb = this.mix(parseInt(color.slice(1, 7), 16), tone, amount);
    return '#' + rgb.toString(16).padStart(6, '0') + color.slice(7);
  }

  private ink(color: string): string {
    if (!this.inks) return color;
    const kept = this.colors.get(color);
    if (kept) return kept;
    const rgb = parseInt(color.slice(1, 7), 16);
    const level = ((rgb >> 16) * 0.27 + ((rgb >> 8) & 255) * 0.59 + (rgb & 255) * 0.14) / 128;
    const lo = this.inks[Math.floor(level)]!;
    const hi = this.inks[Math.floor(level) + 1]!;
    let toned = 0;
    for (const shift of [16, 8, 0]) {
      const channel = (lo >> shift) & 255;
      const lit = channel + (((hi >> shift) & 255) - channel) * (level % 1);
      toned |= Math.round(lit * 0.8 + ((rgb >> shift) & 255) * 0.2) << shift;
    }
    const hex = '#' + toned.toString(16).padStart(6, '0') + color.slice(7);
    this.colors.set(color, hex);
    return hex;
  }

  range(low: number, high: number): number {
    this.seed = (this.seed + 0x6d2b79f5) | 0;
    let n = this.seed;
    n = Math.imul(n ^ (n >>> 15), n | 1);
    n ^= n + Math.imul(n ^ (n >>> 7), n | 61);
    return low + (((n ^ (n >>> 14)) >>> 0) / 4294967296) * (high - low);
  }

  wash(top: number, bottom: number, from: string, to: string): CanvasGradient {
    const ink = this.ctx.createLinearGradient(0, top, 0, bottom);
    ink.addColorStop(0, this.ink(from));
    ink.addColorStop(1, this.ink(to));
    return ink;
  }

  block(ink: Ink, x: number, y: number, width: number, height = width): void {
    this.ctx.fillStyle = typeof ink === 'string' ? this.ink(ink) : ink;
    this.ctx.fillRect(x, y, width, height);
  }

  cut(ink: Ink, path: string, x = 0, y = 0, sx = 1, sy = sx): void {
    const ctx = this.ctx;
    ctx.save();
    ctx.translate(x, y);
    ctx.scale(sx, sy);
    ctx.fillStyle = typeof ink === 'string' ? this.ink(ink) : ink;
    ctx.fill(new Path2D(path));
    ctx.restore();
  }

  stamp(x: number, y: number, sx: number, sy = sx): (ink: Ink, path: string) => void {
    return (ink, path) => this.cut(ink, path, x, y, sx, sy);
  }

  // The same edge places the roots and then covers their ends, including on slopes.
  bank(ink: string, edge: [number, number][], plant?: (ground: (x: number) => number) => void): void {
    plant?.((x) => {
      const i = edge.findIndex(([right], index) => index > 0 && right >= x);
      if (i < 0 || x < edge[0][0]) throw new RangeError('Plant outside the bank');
      const [left, y] = edge[i - 1];
      const [right, end] = edge[i];
      return y + ((end - y) * (x - left)) / (right - left) + 5;
    });
    this.cut(ink, 'M' + edge.map(([x, y]) => x + ' ' + y).join('L') + 'V750H' + edge[0][0] + 'Z');
  }

  sky(
    top: string,
    horizon: string,
    clouds: string,
    sun: string,
    x: number,
    y: number,
    size: number,
    clearSky?: [number, number],
  ): void {
    this.daylight = { sky: this.wash(0, 330, top, horizon), sun, x, y, size };
    const weather = this.seed >>> 30;
    const shapes = weather === 1 ? CIRRUS : CLOUDS;
    for (let i = 0; i < 13; i++) {
      const left = -1240 + i * 150 + this.range(-60, 60);
      const base = this.range(36, 219);
      const scale = this.range(0.35, 1.16);
      if (weather === 2 && i % 3) continue;
      const start = left - 19 * scale;
      const end = left + 240 * scale;
      if (clearSky && start < clearSky[1] && end > clearSky[0]) continue;
      if (base > y - size && base < y + size && start < x + size && end > x - size) continue;
      this.cut(clouds, shapes[i % shapes.length], left, base, scale);
    }
  }

  // Draw the sky last, behind the actual terrain. The nearest ink in the sun's padded
  // square limits its size, even if a branch or a distant summit moves into that space.
  finish(): void {
    if (!this.daylight) return;
    const { sky, sun, x, y, size } = this.daylight;
    const ctx = this.ctx;
    const { a, d: scale, e, f } = ctx.getTransform();
    const cx = e + x * a;
    const cy = f + y * scale;
    const margin = 10 * scale;
    const radius = Math.ceil((size * scale) / 2 + margin + 2);
    const side = 2 * radius;
    const left = Math.floor(cx) - radius;
    const top = Math.floor(cy) - radius;
    const half = Math.min(size / 2, (this.clearance(cx, cy, left, top, side) - margin) / scale);
    ctx.globalCompositeOperation = 'destination-over';
    if (half >= size / 4) this.block(sun, x - half, y - half, half * 2);
    this.block(sky, -2400, 0, 3500, 750);
    ctx.globalCompositeOperation = 'source-over';
  }

  private clearance(cx: number, cy: number, left: number, top: number, side: number): number {
    const ctx = this.ctx;
    let room = Math.min(side / 2, cx, cy, ctx.canvas.width - cx, ctx.canvas.height - cy);
    let pixels: Uint8ClampedArray;
    try {
      pixels = ctx.getImageData(left, top, side, side).data;
    } catch {
      // Canvas readback can be disabled. Leave the patch of sky clear.
      return 0;
    }
    for (let i = 3; i < pixels.length; i += 4) {
      if (!pixels[i]) continue;
      const at = i >> 2;
      const dx = Math.abs(left + (at % side) + 0.5 - cx);
      const dy = Math.abs(top + Math.floor(at / side) + 0.5 - cy);
      room = Math.min(room, Math.max(dx, dy) - 0.5);
    }
    return room;
  }

  /** Layers of distant country with long intervening flats and small stepped edges. */
  ridge(ink: Ink, baseline: number, relief: number, step = 11): void {
    let path = 'M-2400 750';
    const phase = this.range(0, 6);
    for (let x = -2400; x < 1110; x += step * Math.floor(this.range(1, 5))) {
      const slope = 0.54 * Math.sin(x / 97 + phase) + 0.35 * Math.sin(x / 42 - phase) + this.range(-0.15, 0.15);
      path += `H${x}V${Math.round((baseline + relief * slope) / 5) * 5}`;
    }
    this.cut(ink, path + 'H1150V750Z');
  }

  water(y: number, top: string, bottom: string, shine: string, x: number): void {
    this.block(this.wash(y, 490, top, bottom), -2400, y, 3500, 400);
    for (let i = 0; i < 95; i++) {
      this.block('#fff4d943', this.range(-940, 650), y + this.range(0, 120), this.range(9, 81), this.range(1, 3));
    }
    for (let d = 0; d < 145; d += this.range(3, 10)) {
      const w = this.range(18, 83) * (1 - d / 220);
      this.block(shine, x + this.range(-22, 22) - w / 2, y + d, w, this.range(2, 6));
    }
  }
}

const FIR =
  'M-2 0v-14l-13 3 2-4-10 1 11-13-4 1 6-10-10 4 11-15-6 2 7-11-7 2 8-15-4 3 6-14h-3l7-21 5 21-2-2 5 15-3-1 8 14-6-2 6 10-3-1 9 15-9-3 7 11-5-2 11 14-11-3 3 4-13-3V0Z';

export function firs(p: Print, ink: string, start: number, end: number, y: number, height: number): void {
  for (let x = start; x < end; x += p.range(0.11, 0.28) * height) {
    p.cut(ink, FIR, x, y, (p.range(0.32, 1.1) * height) / 100);
  }
}

/** A reusable tile of paper grain, kept finer than the landscape details. */
let grain: HTMLCanvasElement | undefined;

export function texture(ctx: CanvasRenderingContext2D, width: number, height: number): void {
  if (!grain) {
    const tile = ctx.canvas.ownerDocument.createElement('canvas');
    const side = 384;
    tile.width = tile.height = side;
    const paper = tile.getContext('2d');
    if (!paper) return;
    const dots = paper.createImageData(side, side);
    const p = new Print(paper, 52);
    for (let i = 0; i < dots.data.length; i += 4) {
      const bright = p.range(0, 1) > 0.53;
      dots.data[i] = bright ? 255 : 42;
      dots.data[i + 1] = bright ? 228 : 19;
      dots.data[i + 2] = bright ? 176 : 42;
      dots.data[i + 3] = p.range(0, 1) ** 2 * 26;
    }
    paper.putImageData(dots, 0, 0);
    grain = tile;
  }

  const pattern = ctx.createPattern(grain, 'repeat');
  if (!pattern) return;
  const scale = Math.max(0.9, height / 550);
  ctx.setTransform(scale, 0, 0, scale, 0, 0);
  ctx.fillStyle = pattern;
  ctx.fillRect(0, 0, width / scale, height / scale);
}
