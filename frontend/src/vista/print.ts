import { lighting, type Tone } from './lighting';

type Ink = string | CanvasGradient;

const CLOUDS = [
  'M0 0h34v-6h23v-9h12v-8h57v7h16v6h31v5h28v5Z M149 4h73v3h-73Z',
  'M0 0v-4h39v-7h27v-5h53v-8h33v9h15v6h29v5h38v4Z M-19 6h98v3h-98Z',
  'M0 0h16v-6h24v-10h18v-14h28v7h19v10h38v8h41v5Z M101 5h51v3h-51Z',
];
const CIRRUS = [
  'M0 0l67-5 41-10 89 9 31 6-84-2-29 3Z M80 6l51-2 17 3-32 1Z',
  'M0 0l32-6 34-1 48-12 30 9 51 3 35 7-75-3-31 4Z M46-14l35-6 14 2Z',
];

/** (0, 0) is the top of the print over the landmark. */
export class Print {
  private readonly mix?: ReturnType<typeof lighting>;

  constructor(
    readonly ctx: CanvasRenderingContext2D,
    private seed: number,
    hue?: number,
  ) {
    this.mix = hue === undefined ? undefined : lighting(hue);
  }

  tint(color: string, tone: Tone, amount = 1): string {
    if (!this.mix) return color;
    const rgb = this.mix(parseInt(color.slice(1, 7), 16), tone, amount);
    return '#' + rgb.toString(16).padStart(6, '0') + color.slice(7);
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
    ink.addColorStop(0, from);
    ink.addColorStop(1, to);
    return ink;
  }

  block(ink: Ink, x: number, y: number, width: number, height = width): void {
    this.ctx.fillStyle = ink;
    this.ctx.fillRect(x, y, width, height);
  }

  cut(ink: Ink, path: string, x = 0, y = 0, sx = 1, sy = sx): void {
    const ctx = this.ctx;
    ctx.save();
    ctx.translate(x, y);
    ctx.scale(sx, sy);
    ctx.fillStyle = ink;
    ctx.fill(new Path2D(path));
    ctx.restore();
  }

  stamp(x: number, y: number, sx: number, sy = sx): (ink: Ink, path: string) => void {
    return (ink, path) => this.cut(ink, path, x, y, sx, sy);
  }

  /** Paints behind everything that is there, so what is nearest comes first. */
  behind(paint: () => void): void {
    this.ctx.globalCompositeOperation = 'destination-over';
    paint();
    this.ctx.globalCompositeOperation = 'source-over';
  }

  /** Paints around a new origin, leaning by an angle. */
  lean(x: number, y: number, angle: number, paint: () => void): void {
    this.ctx.save();
    this.ctx.translate(x, y);
    this.ctx.rotate(angle);
    paint();
    this.ctx.restore();
  }

  /** The sun, then clouds that keep clear of it, then the sky itself. Call it last, inside `behind`. */
  sky(
    [top, horizon]: readonly [string, string],
    cloud: string,
    sun: string,
    [x, y]: readonly [number, number],
    size: number,
  ): void {
    const half = this.room(x, y, size);
    if (half >= size / 4) this.block(sun, x - half, y - half, half * 2);
    const weather = Math.floor(this.range(0, 4));
    const shapes = weather === 1 ? CIRRUS : CLOUDS;
    for (let left = -2000; left < 1500; left += 150) {
      const at = left + this.range(-60, 60);
      const base = this.range(36, 219);
      const scale = this.range(0.35, 1.16);
      const shape = shapes[Math.floor(this.range(0, shapes.length))];
      if (weather === 2 && this.range(0, 3) < 2) continue;
      if (base > y - size && base < y + size && at - 19 * scale < x + size && at + 240 * scale > x - size) continue;
      this.cut(cloud, shape, at, base, scale);
    }
    this.block(this.wash(0, 330, top, horizon), -2600, 0, 5200, 750);
  }

  /** Half the side of the largest square around a point that touches no ink. */
  private room(x: number, y: number, size: number): number {
    const ctx = this.ctx;
    const { a, d: scale, e, f } = ctx.getTransform();
    const cx = e + x * a;
    const cy = f + y * scale;
    const margin = 10 * scale;
    const radius = Math.ceil((size * scale) / 2 + margin + 2);
    const side = 2 * radius;
    const left = Math.floor(cx) - radius;
    const top = Math.floor(cy) - radius;
    let room = Math.min(radius, cx, cy, ctx.canvas.width - cx, ctx.canvas.height - cy);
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
    return Math.min(size / 2, (room - margin) / scale);
  }

  /** Distant country with long flats and small steps. */
  ridge(ink: Ink, baseline: number, relief: number, step = 11): void {
    let path = 'M-2600 750';
    const phase = this.range(0, 6);
    for (let x = -2600; x < 2600; x += step * Math.floor(this.range(1, 5))) {
      const slope = 0.54 * Math.sin(x / 97 + phase) + 0.35 * Math.sin(x / 42 - phase) + this.range(-0.15, 0.15);
      path += `H${x}V${Math.round((baseline + relief * slope) / 5) * 5}`;
    }
    this.cut(ink, path + 'H2600V750Z');
  }
}

/** Paper grain, made once and finer than the landscape's details. */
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
