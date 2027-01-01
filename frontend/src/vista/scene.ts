import { plants, type PlantName } from './plants';
import { land, type Place, type PlaceName } from './places';
import type { Print } from './print';
import { heightAt, mix, path, type Point, type Tones } from './shapes';

/** From shadow to highlight, then the pale fur, skin or plate below. */
export type Coat = readonly [
  dark: string,
  shade: string,
  mid: string,
  light: string,
  glint: string,
  belly: string,
  bellyShade: string,
];
/** A line along the giant on which land lies, this deep. */
export interface Slope {
  line: readonly Point[];
  depth: number;
  /** How large things grow here. */
  size?: number;
}
type Box = readonly [left: number, top: number, right: number, bottom: number];
export interface Giant {
  /** Where it can live, and what it wears there. */
  homes: Partial<Record<PlaceName, Coat>>;
  /** What it must lie on. Without it, it takes the place as it comes. */
  ground?: 'water' | 'dry';
  /** Where the sky is open enough for the sun. */
  suns: readonly Point[];
  /** Where it meets the ground or the water. */
  foot: number;
  slopes: readonly Slope[];
  /** Ears, horns and faces: nothing grows in front of them. */
  clear?: readonly Box[];
  body(p: Print, coat: Coat, place: Place): void;
  /** What lies in front of the land. */
  front?(p: Print, coat: Coat, place: Place): void;
  /** What lies in front of the water. */
  over?(p: Print, coat: Coat): void;
  /** The line where it meets the water. */
  waves: string;
}

const meets = (a: Box, b: Box): boolean => a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1];

/** The player's own house: the same one on every giant. */
function house(p: Print, x: number, y: number): void {
  const c = p.stamp(x, y, 0.58);
  c('#4d2431', 'M-20 3v-24h40v24Z');
  c('#ffd98a', 'M-13-5v-10h10v10Z M5 0v-15h9v15Z');
  c('#b93f38', 'M-29-18l11-14 16-12h10l14 12 11 14Z');
  c('#f2774b', 'M-29-18l11-14 16-12h5l-14 15-5 11Z');
}

/** Turf that hangs over the slope in jagged tongues, lit where it faces the light. */
function turf(p: Print, { line, depth }: Slope, tones: Tones): void {
  const [start, end] = [line[0][0], line[line.length - 1][0]];
  const xs = new Set(line.map(([x]) => x));
  for (let x = start; x < end; x += p.range(14, 24)) xs.add(x);
  const along = [...xs].sort((a, b) => a - b);
  const thin = (x: number): number => Math.min(1, (x - start) / 46, (end - x) / 46);
  const top = along.map((x): Point => [x, heightAt(line, x) - 1]);
  const hang = (share: number, jag: number): Point[] =>
    along
      .map((x, i): Point => [x, heightAt(line, x) + depth * thin(x) * (share + (i % 2 ? jag : -jag) * p.range(0.5, 1))])
      .reverse();
  p.cut(tones[0], path([...top, ...hang(0.86, 0.24)]));
  p.cut(tones[1], path([...top, ...hang(0.46, 0.08)]));
  const lit = (x: number): number =>
    Math.max(0, Math.min(1, 0.72 - (heightAt(line, x + 9) - heightAt(line, x - 9)) / 18));
  p.cut(
    tones[2],
    path([...top, ...along.map((x): Point => [x, heightAt(line, x) + depth * 0.24 * thin(x) * lit(x)]).reverse()]),
  );
}

/** Lays the land on the giant. Nothing stands in front of the house or the sun, and only a flock stands close. */
export function settle(p: Print, { slopes, clear = [] }: Giant, place: Place, sun: Box): void {
  const main = slopes[0].line;
  const ends = (line: readonly Point[]): [number, number] => [line[0][0], line[line.length - 1][0]];
  const [from, to] = ends(main);
  let home = from + (to - from) * p.range(0.28, 0.72);
  // The house wants level ground.
  for (let i = 0; i < 12 && Math.abs(heightAt(main, home + 16) - heightAt(main, home - 16)) > 9; i++) {
    home = from + (to - from) * p.range(0.2, 0.8);
  }
  const floor = Math.max(heightAt(main, home - 12), heightAt(main, home + 12)) + 1;
  const taken: { box: Box; flock: boolean }[] = [
    { box: [home - 20, floor - 34, home + 20, floor + 6], flock: false },
    ...[sun, ...clear].map((box) => ({ box, flock: false })),
  ];
  const plant = (name: PlantName, x: number, y: number, size: number, shade: number): boolean => {
    const { draw, width, height, flock = false } = plants[name] as (typeof plants)[PlantName] & { flock?: boolean };
    const half = width * size * 0.5;
    const box: Box = [x - half, y - height * size, x + half, y];
    const room: Box = flock ? [x - half * 0.45, box[1], x + half * 0.45, y] : box;
    if (box[1] < 8) return false;
    if (taken.some((other) => meets(other.flock && flock ? room : box, other.box))) return false;
    taken.push({ box: flock ? room : box, flock });
    const dim = (ink: string): string => mix(ink, place.shore[1], shade);
    draw(p, x, y, size, [dim(place.leaf[0]), dim(place.leaf[1]), dim(place.leaf[2])], dim(place.wood));
    return true;
  };
  const row = (slope: Slope, sink: number, low: number, high: number, shade: number, gaps: number): void => {
    const { line, size: growth = 1 } = slope;
    const end = line[line.length - 1][0] - 8;
    for (let x = line[0][0] + 8; x < end;) {
      const name = place.plants[Math.floor(p.range(0, place.plants.length))];
      const kind = plants[name] as { width: number; height: number; flock?: boolean };
      // Every kind has its own size; on the land they are all about as tall as a tree is to a house.
      const size = ((growth * 46) / kind.height) * p.range(low, high);
      const step = kind.width * size * (kind.flock ? 0.55 : 1.04);
      if (p.range(0, 1) > gaps)
        plant(name, x + step / 2, heightAt(line, x + step / 2) + sink * slope.depth + 2, size, shade);
      x += step * p.range(1, kind.flock ? 1.5 : 1.8);
    }
  };
  // One that stands out, away from the house, on the widest slope.
  const wide = slopes.reduce((best, slope) =>
    ends(slope.line)[1] - ends(slope.line)[0] > ends(best.line)[1] - ends(best.line)[0] ? slope : best,
  );
  const [left, right] = ends(wide.line);
  for (let i = 0; i < 24; i++) {
    const x = left + (right - left) * p.range(0.12, 0.88);
    const size = (((wide.size ?? 1) * 46) / plants[place.tall].height) * p.range(1.7, 2.3) * (1 - i * 0.022);
    if (Math.abs(x - home) > 34 && plant(place.tall, x, heightAt(wide.line, x) + 3, size, 0)) break;
  }
  for (const slope of slopes) row(slope, 0, 0.7, 1.25, 0.12, 0.12);
  for (const slope of slopes) turf(p, slope, place.turf);
  house(p, home, floor);
  for (const slope of slopes) if (slope.depth > 30) row(slope, 0.42, 0.5, 0.78, 0, 0.3);
}

/** The giant's own broken mirror image in the water. */
export function mirror(p: Print, foot: number, strength: number): void {
  const { ctx } = p;
  const { canvas } = ctx;
  const { d: scale, f } = ctx.getTransform();
  const line = Math.round(f + foot * scale);
  const band = Math.max(2, Math.round(3.5 * scale));
  const image = canvas.ownerDocument.createElement('canvas');
  image.width = canvas.width;
  image.height = band * 30;
  const into = image.getContext('2d');
  if (!into) return;
  for (let i = 0; i < 30; i++) {
    const from = line - Math.round((i + 1) * band * 1.25);
    if (from < 0) break;
    into.globalAlpha = strength * (1 - i / 30);
    const sway = Math.round(Math.sin(i * 2.1 + 0.6) * Math.min(9, 1.5 + i * 0.5) * scale);
    into.drawImage(canvas, 0, from, canvas.width, band, sway, i * band, canvas.width, band);
  }
  ctx.save();
  ctx.resetTransform();
  ctx.drawImage(image, 0, line);
  ctx.restore();
}

/** The dark ground in front, with its own plants at the sides. They stay below and left of the giant. */
export function shore(p: Print, place: Place): void {
  const near = p.tint(place.shore[0], 'silhouette');
  const behind = p.tint(place.shore[1], 'silhouette', 0.7);
  const [edge, slope] = land(place.lands[Math.floor(p.range(0, place.lands.length))]);
  const grow = (ink: string, x: number, y: number, height: number): void => {
    const name = place.edge[Math.floor(p.range(0, place.edge.length))];
    plants[name].draw(p, x, y, height / plants[name].height, [ink, ink, ink], ink);
  };
  const ground = (line: readonly Point[]): string =>
    path([...line, [line[line.length - 1][0], 760], [line[0][0], 760]]);
  const root = (line: readonly Point[], x: number): number => heightAt(line, x) + 8;
  p.cut(behind, ground(slope));
  for (let x = -600; x < -470; x += p.range(34, 70)) grow(behind, x, root(slope, x), p.range(80, 150));
  p.cut(near, ground(edge));
  for (let x = -610; x < -440; x += p.range(40, 86))
    grow(near, x, root(edge, x), p.range(90, 170) * (x < -500 ? 1 : 0.7));
  for (let x = p.range(300, 340); x < 420; x += p.range(36, 70)) grow(near, x, root(edge, x), p.range(50, 84));
  for (let x = p.range(520, 620); x < 1100; x += p.range(70, 190)) grow(near, x, root(edge, x), p.range(70, 150));
  if (place.far !== 'cavern') return;
  let roof = 'M1150-10H-2400V36';
  for (let x = -2400, i = 0; x < 1150; x += p.range(38, 82), i++) {
    const y = p.range(0, 12);
    roof += `L${x} ${y}L${x + 14} ${y + 14 + p.range(4, i % 3 ? 14 : 28)}L${x + 26} ${y + 4}`;
  }
  p.cut(near, roof + 'L1150 6Z');
}
