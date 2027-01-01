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
    [-130, 96],
    [-240, 92],
    [280, 84],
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
    // Its far eye, then the body.
    p.cut(low, 'M-196 222L-212 186-240 160-262 150-256 138-228 148-200 176-182 216Z');
    p.cut(low, 'M-274 146L-266 132-250 130-240 142-246 156-264 158Z');
    p.cut(
      low,
      'M-240 342L-246 300-240 262-252 236-240 212-206 200-170 206-148 232-132 270-96 294-20 306 130 318 262 312 330 326 374 342Z',
    );
    p.cut(
      skin,
      'M-240 342L-246 300-240 262-252 236-240 212-206 200-176 206-176 240-164 280-120 312-40 324 130 332 340 332 374 342Z',
    );
    p.cut(high, 'M-246 300L-240 262-252 236-240 212-206 200-190 203-212 220-216 250-212 290-206 330-240 340Z');
    p.cut(low, 'M-250 238l22 8 20-4-18 11-22-5Z');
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
    // The near eye hangs, too tired.
    p.cut(skin, 'M-212 212L-232 172-268 152-300 156-302 142-264 136-222 158-192 206Z');
    p.cut(high, 'M-216 206L-236 170-270 148-300 152-302 142-264 136-226 160Z');
    p.cut(skin, 'M-326 154L-318 134-298 126-280 136-278 158-292 172-314 172Z');
    p.cut(high, 'M-326 154L-318 134-298 126-288 132-306 142-314 166Z');
    asleep(p, -302, 153, 0.72, '#2a1a30');
  },
};
