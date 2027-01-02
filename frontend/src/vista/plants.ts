import type { Print } from './print';
import { crown, mix, plate, type Tones } from './shapes';

/** Roots at (x, y). `leaf` is from dark to light. */
type Draw = (p: Print, x: number, y: number, size: number, leaf: Tones, wood: string) => void;
/** Width and height at size 1. Plants of a flock may stand in front of each other. */
export type Plant = { draw: Draw; width: number; height: number; flock?: boolean };

/** On the shore everything is one dark ink. */
const flat = ([dark, , light]: Tones): boolean => dark === light;

const FIR =
  'M-2 0v-14l-13 3 2-4-10 1 11-13-4 1 6-10-10 4 11-15-6 2 7-11-7 2 8-15-4 3 6-14h-3l7-21 5 21-2-2 5 15-3-1 8 14-6-2 6 10-3-1 9 15-9-3 7 11-5-2 11 14-11-3 3 4-13-3V0Z';
const fir: Draw = (p, x, y, size, leaf) => p.cut(leaf[0], FIR, x, y, size);
const frosted: Draw = (p, x, y, size, leaf) => {
  p.cut(leaf[0], FIR, x, y, size);
  p.cut(
    leaf[2],
    'M0-103L-5-84-9-76-3-79-12-64-4-67 0-84Z M-13-46L-20-33-8-38-4-50Z M-15-28L-25-13-10-18-6-32Z',
    x,
    y,
    size,
  );
};

const broadleaf =
  (width: number, height: number, trunk: number): Draw =>
  (p, x, y, size, leaf, wood) => {
    const t = p.stamp(x, y, size);
    t(
      wood,
      `M-4 2L-3-${trunk * 0.5}-14-${trunk}-9-${trunk + 4} 0-${trunk * 0.7} 10-${trunk + 6} 15-${trunk + 2} 4-${trunk * 0.5} 5 2Z`,
    );
    crown(
      p,
      x,
      y - (trunk + height * 0.4) * size,
      width * size,
      height * size,
      leaf,
      Math.max(4, Math.min(7, 7 * size)),
    );
  };

const birch: Draw = (p, x, y, size, leaf) => {
  const t = p.stamp(x, y, size);
  t('#f3e3cd', 'M-4 2L-3-52H4L5 2Z');
  t('#b79a8f', 'M1 2L1-52H4L5 2Z');
  t('#4a2c34', 'M-4-8h5v3h-5Z M0-20h4v3h-4Z M-3-32h4v3h-4Z');
  crown(p, x, y - 62 * size, 50 * size, 50 * size, leaf, Math.max(4, Math.min(7, 7 * size)));
};

const acacia: Draw = (p, x, y, size, leaf, wood) => {
  p.cut(wood, 'M-4 2L-2-18-20-40-16-44 0-26 14-52 20-50 6-18 6 2Z', x, y, size);
  crown(p, x - 18 * size, y - 46 * size, 52 * size, 14 * size, leaf, Math.max(4, 6 * size));
  crown(p, x + 18 * size, y - 60 * size, 66 * size, 17 * size, leaf, Math.max(4, 6 * size));
};

const palm: Draw = (p, x, y, size, leaf, wood) => {
  const t = p.stamp(x, y, size);
  t(wood, 'M-5 2L-2-26 6-58 12-58 5-26 5 2Z');
  t(leaf[0], 'M9-60L32-64 50-50 56-32 40-46 20-50Z M9-58L22-42 24-20 12-38Z M8-58L-8-44-14-22-2-40Z');
  t(leaf[1], 'M10-60L-12-72-36-64-46-44-28-56-6-56Z M9-62L24-82 46-82 30-74Z');
  t(leaf[2], 'M10-60L-2-84-22-92-10-78Z M10-60L-12-72-36-64-14-66Z');
};

const bamboo: Draw = (p, x, y, size, leaf) => {
  const t = p.stamp(x, y, size);
  t(leaf[1], 'M-3 2V-26H3V2Z M-3-28V-56H3V-28Z M-3-58V-84H3V-58Z M-3-86V-108H3V-86Z');
  t(leaf[2], 'M-3 2V-26H-1V2Z M-3-28V-56H-1V-28Z M-3-58V-84H-1V-58Z');
  t(
    leaf[0],
    'M2-58L18-66 30-60 16-58Z M-2-84L-20-94-30-88-16-84Z M2-88L20-104 32-102 18-92Z M-2-108L-14-126-10-110Z M1-108L12-122 10-108Z',
  );
};

const cactus: Draw = (p, x, y, size, leaf) => {
  p.cut(leaf[0], 'M-5 2V-44l3-4h5l3 4V-22h7v-12l3-3h3l3 3v20H6V2Z M-5-12h-12V-28l3-3h3l3 3v8h3Z', x, y, size);
  p.cut(leaf[2], 'M-5 2V-44l3-4h2V2Z M-17-28l3-3v14h-3Z', x, y, size);
};
const scrub: Draw = (p, x, y, size, _leaf, wood) =>
  p.cut(wood, 'M-1 2L-2-8-14-20-4-12-5-24 0-12 8-26 5-11 15-16 2-5 2 2Z', x, y, size);

const toadstool =
  (dark: string, mid: string, light: string): Draw =>
  (p, x, y, size, leaf) => {
    const ink = flat(leaf) ? leaf[0] : undefined;
    const c = p.stamp(x, y, size);
    c(ink ?? '#8f7280', 'M-9 4L-7-40-12-62H14L9-36 11 4Z');
    c(ink ?? '#f4dcc0', 'M-9 4L-7-40-12-62H2L-1-36 0 4Z');
    c(ink ?? '#5b2340', 'M-56-62L-30-54 30-54 58-62 30-70-30-70Z');
    c(ink ?? '#e9c5b0', 'M-44-61L-26-57 20-57 30-61Z');
    c(ink ?? dark, 'M-58-62L-62-78-48-104-20-122 14-124 44-110 62-82 58-62 20-68-22-68Z');
    if (ink) return;
    c(mid, 'M-58-62L-62-78-48-104-20-122 14-124 30-98 20-68-22-68Z');
    c(light, 'M-62-78L-48-104-20-122 14-124-8-106-34-96Z');
    c(
      '#fff0d2',
      'M-38-96l12-7 8 7-10 9Z M2-112l15-3 7 9-16 5Z M-4-86l16-2 3 12-17 1Z M36-92l11 2 3 12-11-3Z M-50-76l11-4 3 10-11 2Z',
    );
  };

const column: Draw = (p, x, y, size, leaf, wood) => {
  const lit = flat(leaf) ? 0 : 1;
  for (const [dx, height, width] of [
    [-11, 34, 11],
    [0, 62, 13],
    [13, 22, 10],
  ]) {
    p.block(wood, x + dx * size, y - height * size, width * size, height * size + 3);
    p.block(mix(wood, '#a88a90', 0.34 * lit), x + dx * size, y - height * size, width * size * 0.45, height * size + 3);
    p.block(mix(wood, '#c9a8a0', 0.5 * lit), x + dx * size, y - height * size, width * size, 3.5 * size);
  }
};

const shard: Draw = (p, x, y, size, leaf) => {
  const at = (points: [number, number][]): [number, number][] => points.map(([a, b]) => [x + a * size, y + b * size]);
  const inks = [mix(leaf[0], '#3d6f9c', 0.6), '#5fa6cf', '#a8e0ee', '#f2feff'];
  plate(
    p,
    at([
      [-24, 4],
      [-22, -30],
      [-12, -42],
      [-4, -28],
      [-4, 4],
    ]),
    inks,
    0.5,
  );
  plate(
    p,
    at([
      [-9, 4],
      [-10, -62],
      [2, -84],
      [13, -60],
      [12, 4],
    ]),
    inks,
    0.5,
  );
  plate(
    p,
    at([
      [11, 4],
      [13, -24],
      [21, -34],
      [27, -20],
      [26, 4],
    ]),
    inks,
    0.5,
  );
};

const reed: Draw = (p, x, y, size, leaf) =>
  p.cut(
    leaf[0],
    'M-2 4L-1-110 1-110 2 4Z M-5-112L-5-150-2-156 2-156 5-150 5-112Z M2 2L22-70 34-96 26-60 6 4Z M-3 2L-20-50-36-66-26-34-6 4Z',
    x,
    y,
    size,
  );

export const plants = {
  fir: { draw: fir, width: 46, height: 103, flock: true },
  frosted: { draw: frosted, width: 46, height: 103, flock: true },
  oak: { draw: broadleaf(60, 44, 24), width: 62, height: 70 },
  blossom: { draw: broadleaf(76, 42, 36), width: 78, height: 84 },
  jungle: { draw: broadleaf(92, 34, 66), width: 92, height: 102 },
  birch: { draw: birch, width: 52, height: 90 },
  acacia: { draw: acacia, width: 92, height: 74 },
  palm: { draw: palm, width: 92, height: 94 },
  bamboo: { draw: bamboo, width: 40, height: 128, flock: true },
  cactus: { draw: cactus, width: 38, height: 48 },
  scrub: { draw: scrub, width: 28, height: 26 },
  redcap: { draw: toadstool('#7d1f3c', '#d1343f', '#ff6a50'), width: 122, height: 126 },
  browncap: { draw: toadstool('#8a4330', '#dd7d3c', '#ffb765'), width: 122, height: 126 },
  crimson: { draw: broadleaf(54, 28, 32), width: 56, height: 64 },
  column: { draw: column, width: 38, height: 64 },
  shard: { draw: shard, width: 54, height: 86 },
  reed: { draw: reed, width: 60, height: 158, flock: true },
} satisfies Record<string, Plant>;
export type PlantName = keyof typeof plants;
