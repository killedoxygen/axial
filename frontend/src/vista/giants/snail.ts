import type { Giant } from '../scene';
import { asleep, mix, path, plate, type Point } from '../shapes';
import { coats } from './coats';

const [X, Y, R] = [112, 202, 138];
/** A point on the seam of the shell, which winds in from the rim and halves with every turn. */
const seam = (turns: number, width = 1): Point => {
  const [angle, radius] = [(0.3 + turns) * 2 * Math.PI, R * 0.52 ** Math.max(0, turns) * width];
  return [X + Math.cos(angle) * radius, Y + Math.sin(angle) * radius];
};
const TURN = 13;

/** Carries the hill it lives on. */
export const snail: Giant = {
  homes: { mushroom: coats.ember, jungle: coats.sandstone, cherry: coats.plum, forest: coats.tawny },
  suns: [
    [-76, 74],
    [280, 84],
    [-336, 112],
  ],
  foot: 342,
  waves: 'M-300 344l100-4 60 4-90 5Z M-60 346l140-4 80 4-130 5Z M220 344l110-3 50 3-80 4Z',
  slopes: [
    {
      line: [
        [-4, 129],
        [16, 104],
        [46, 82],
        [80, 69],
        [116, 64],
        [154, 71],
        [188, 90],
        [212, 113],
        [230, 139],
      ],
      depth: 32,
      size: 0.85,
    },
  ],
  body(p, [dark, shade, mid, light, glint, belly, pale]) {
    const [low, skin, high] = [mix(pale, dark, 0.35), mix(pale, belly, 0.25), belly];
    const eye = (x: number, y: number, size: number, ink: string, lit: string): void => {
      p.cut(ink, 'M-26 0L-22-16-8-26 10-25 23-14 26 4 18 20 2 27-15 22Z', x, y, size);
      p.cut(lit, 'M-26 0L-22-16-8-26 10-25-2-14-10 2-16 20Z', x, y, size);
      asleep(p, x, y + 3, size * 0.82, '#2a1a30');
    };
    // The far eye on its stalk.
    p.cut(low, 'M-238 196L-256 156-262 116-246 112-236 152-214 190Z');
    eye(-256, 100, 0.84, low, skin);
    p.cut(
      low,
      'M-218 342L-236 306-240 270-262 252-272 226-262 200-236 182-198 176-164 188-144 216-136 256-104 286-20 306 130 318 262 312 330 326 374 342Z',
    );
    p.cut(
      skin,
      'M-218 342L-236 306-240 270-262 252-272 226-262 200-236 182-198 176-176 180-168 214-176 262-150 296-90 318-20 326 130 332 340 332 374 342Z',
    );
    p.cut(
      high,
      'M-236 306L-240 270-262 252-272 226-262 200-236 182-198 176-222 196-236 222-226 250-212 290-206 342H-218Z',
    );
    // It smiles in its sleep.
    p.cut('#2a1a30', 'M-264 230L-250 240-232 242-214 235-204 222-199 225-208 240-230 249-252 247-267 236Z');
    p.cut(low, 'M-240 342L-180 334-60 332 80 336 220 332 330 334 374 342Z');
    // The shell, from its rim to its heart.
    const round = (size: number): string =>
      path(
        Array.from({ length: 26 }, (_, i): Point => [X + Math.cos(i * 0.2417) * size, Y + Math.sin(i * 0.2417) * size]),
      );
    p.cut(dark, round(R));
    for (let i = 2; i < TURN * 3.2; i++) {
      const [a, b] = [i / TURN, (i + 1) / TURN];
      const outer = (turns: number): Point => (turns < 1 ? seam(turns, 0.985 / 0.52 ** turns) : seam(turns - 1, 0.95));
      plate(
        p,
        [outer(a), outer(b), seam(b, 1.02), seam(a, 1.02)],
        i % 2 ? [dark, mid, light, glint] : [dark, mix(mid, shade, 0.5), mix(light, mid, 0.35), light],
        0.66,
      );
    }
    plate(
      p,
      Array.from({ length: 8 }, (_, i): Point => [X + Math.cos(i * 0.785) * 12, Y + Math.sin(i * 0.785) * 12]),
      [dark, mid, light, glint],
    );
    // Its foot, over the shell's edge.
    p.cut(skin, 'M-118 314L-60 300 10 312 110 322 210 314 290 308 340 326 372 342H-130Z');
    p.cut(high, 'M-118 314L-60 300 10 312 110 322 90 328 0 322-70 314-120 326Z');
    p.cut(low, 'M-240 342L-180 334-60 332 80 336 220 332 330 334 374 342Z');
    // The near eye stands a little higher.
    p.cut(skin, 'M-204 196L-192 154-182 108-162 110-164 158-170 200Z');
    p.cut(high, 'M-204 196L-192 154-182 108-172 109-180 156-188 198Z');
    eye(-172, 92, 1, skin, high);
  },
};
