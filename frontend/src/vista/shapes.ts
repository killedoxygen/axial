import type { Print } from './print';

export type Point = [x: number, y: number];
export type Tones = readonly [dark: string, mid: string, light: string];

export const path = (points: readonly Point[]): string =>
  'M' + points.map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`).join('L') + 'Z';

const channels = (color: string): number[] => [1, 3, 5].map((i) => parseInt(color.slice(i, i + 2), 16));

export function mix(from: string, to: string, share: number): string {
  const target = channels(to);
  const mixed = channels(from).map((v, i) => Math.round(Math.max(0, Math.min(255, v + (target[i] - v) * share))));
  return '#' + mixed.map((v) => v.toString(16).padStart(2, '0')).join('');
}

/** A raised plate: a flat middle, and sides that catch the light from the upper left. */
export function plate(
  p: Print,
  corners: readonly Point[],
  [dark, mid, light, glint]: readonly string[],
  middle = 0.62,
): void {
  const cx = corners.reduce((sum, [x]) => sum + x, 0) / corners.length;
  const cy = corners.reduce((sum, [, y]) => sum + y, 0) / corners.length;
  const shrink = (share: number, dx = 0, dy = 0): Point[] =>
    corners.map(([x, y]) => [cx + (x - cx) * share + dx, cy + (y - cy) * share + dy]);
  const rim = shrink(0.965);
  const face = shrink(middle, -3, -5);
  rim.forEach((a, i) => {
    const next = (i + 1) % rim.length;
    const b = rim[next];
    const [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    const lit = (dy * -0.55 - dx * -0.83) / (Math.hypot(dx, dy) || 1);
    p.cut(lit < 0 ? mix(mid, dark, Math.min(1, -lit * 1.1)) : mix(mid, light, lit), path([a, b, face[next], face[i]]));
  });
  p.cut(mix(mid, light, 0.45), path(face));
  const toward = ([x, y]: Point, share: number): Point => [x + (cx - x) * share, y + (cy - y) * share];
  p.cut(glint, path([face[0], face[1], toward(face[1], 0.45), toward(face[0], 0.2)]));
}

/** A crown of leaves in small steps, lit from the upper left. */
export function crown(p: Print, x: number, y: number, width: number, height: number, tones: Tones, step = 7): void {
  const rows = Math.max(2, Math.round(height / step));
  const layer = (share: number, dx: number, until: number): string => {
    let d = '';
    for (let i = 0; i < until; i++) {
      const t = ((i + 0.5) / rows) * 2 - 1;
      const half = (width / 2) * share * Math.sqrt(1 - t * t * 0.92);
      const left = Math.round((x - half + p.range(-step, step)) / step) * step + dx;
      const right = Math.round((x + half + p.range(-step, step)) / step) * step + dx;
      d += `M${left} ${y - height / 2 + i * step}H${right}v${step + 0.5}H${left}Z`;
    }
    return d;
  };
  p.cut(tones[0], layer(1, 0, rows));
  p.cut(tones[1], layer(0.9, -step * 0.7, Math.ceil(rows * 0.72)));
  p.cut(tones[2], layer(0.62, -width * 0.12, Math.ceil(rows * 0.42)));
}

/** Where a line is at x. */
export function heightAt(line: readonly Point[], x: number): number {
  const match = line.findIndex(([right], index) => index > 0 && right >= x);
  const i = match === -1 ? line.length - 1 : match;
  const [left, y] = line[i - 1];
  const [right, end] = line[i];
  return y + ((end - y) * (Math.max(left, Math.min(right, x)) - left)) / (right - left);
}

/** A closed eye. */
export const asleep = (p: Print, x: number, y: number, size: number, ink: string): void =>
  p.cut(ink, 'M-22-4L-17 3-6 9 5 9 16 4 23-5 19-9 11-2 1 2-8 1-17-8Z', x, y, size);
