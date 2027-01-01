import type { Giant } from '../scene';
import { asleep, mix, plate, type Point } from '../shapes';
import { coats } from './coats';

/** A mountain that faces us, with its horns rolled up. */
export const ram: Giant = {
  homes: { snow: coats.stone, forest: coats.tawny, ice: coats.frost, desert: coats.sandstone, nether: coats.basalt },
  suns: [
    [-170, 100],
    [-250, 120],
    [300, 100],
  ],
  foot: 346,
  waves: 'M-240 348l110-4 60 4-90 5Z M-10 350l130-4 70 4-110 5Z M230 348l90-3 40 3-60 4Z',
  slopes: [
    {
      line: [
        [-150, 236],
        [-108, 196],
        [-76, 150],
        [-34, 126],
        [20, 107],
        [70, 99],
        [124, 104],
        [180, 126],
        [222, 152],
        [254, 198],
        [294, 238],
      ],
      depth: 42,
    },
  ],
  body(p, [dark, shade, mid, light, glint, belly, pale]) {
    p.cut(
      mid,
      'M-212 346L-196 296-150 236-108 196-76 150-34 126 20 107 70 98 124 104 180 126 222 152 254 198 294 238 334 296 348 346Z',
    );
    p.cut(shade, 'M70 346L110 240 124 104 180 126 222 152 254 198 294 238 334 296 348 346Z');
    p.cut(dark, 'M180 346L232 290 254 198 294 238 334 296 348 346Z');
    p.cut(light, 'M-212 346L-196 296-150 236-108 196-76 150-34 126 0 114-30 160-64 196-70 240-120 280-140 346Z');
    p.cut(glint, 'M-180 274L-150 236-108 196-76 150-50 135-64 172-92 208-116 246-166 296Z');
    // Wool under its chin.
    for (const [x, y, w, ink] of [
      [-50, 346, 70, light],
      [6, 346, 60, mix(light, mid, 0.4)],
      [66, 346, 70, mid],
      [128, 346, 70, shade],
      [-20, 318, 60, glint],
      [40, 322, 60, light],
      [100, 320, 70, mid],
      [152, 316, 50, shade],
    ] as const) {
      p.cut(ink, `M${x - w * 0.6} ${y}l4-20 ${w * 0.24}-16 ${w * 0.4}-4 ${w * 0.34} 14 ${w * 0.12} 26Z`);
    }
    for (const [x, turn] of [
      [-36, 1],
      [176, -1],
    ]) {
      const inks =
        turn > 0 ? ['#3a2230', '#a86a4c', '#e6ac72', '#ffe0a8'] : ['#2c1a2a', '#7c4a42', '#bb7c58', '#e6ac72'];
      const at = (i: number, inner: number): Point => {
        const share = i / 17;
        const angle = -0.9 - share * 6.9;
        const radius = 88 - share * 66 - inner * (46 - share * 34);
        return [x + turn * Math.cos(angle) * radius, 226 + Math.sin(angle) * radius];
      };
      for (let i = 16; i >= 0; i--) {
        const corners = [at(i, 0), at(i + 1.08, 0), at(i + 1.08, 1), at(i, 1)];
        plate(
          p,
          turn > 0 ? corners : corners.reverse(),
          i % 2 ? inks : [inks[0], mix(inks[1], inks[0], 0.22), mix(inks[2], inks[1], 0.35), inks[2]],
          0.7,
        );
      }
    }
    // Ears, then its long face.
    p.cut(shade, 'M10 214L-30 220-62 240-30 250 14 238Z');
    p.cut(light, 'M10 214L-30 220-62 240-30 234 8 226Z');
    p.cut(dark, 'M130 214L170 220 202 240 170 250 126 238Z');
    p.cut(mid, 'M70 150L106 160 130 190 128 236 114 286 98 326 70 338 42 326 26 286 12 236 10 190 34 160Z');
    p.cut(shade, 'M70 150L106 160 130 190 128 236 114 286 98 326 70 338 88 280 94 220Z');
    p.cut(light, 'M70 150L34 160 10 190 12 236 26 286 42 326 46 280 50 220Z');
    p.cut(glint, 'M70 150L50 156 54 214 58 276 66 300 80 300 84 276 86 214 90 156Z');
    p.cut(pale, 'M42 302L58 290 82 290 98 302 98 326 70 338 42 326Z');
    p.cut(belly, 'M42 302L58 290 76 290 66 304 60 332 42 326Z');
    p.cut('#241a2c', 'M52 304l11 4-2 7-10-4Z M88 304l-11 4 2 7 10-4Z M69 314h3v10l14 4-1 3-15-4-15 4-1-3 15-4Z');
    asleep(p, 32, 226, 0.75, '#241a2c');
    asleep(p, 108, 226, 0.75, '#241a2c');
    p.cut(belly, 'M30 166L42 146 58 150 70 138 84 150 100 146 112 166 96 176 82 170 70 184 56 170 44 176Z');
    p.cut(pale, 'M70 138L84 150 100 146 112 166 96 176 82 170 70 184Z');
  },
};
