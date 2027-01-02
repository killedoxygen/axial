import type { Giant } from '../scene';
import { asleep, mix } from '../shapes';
import { coats } from './coats';

/** A cliff that sleeps standing up. */
export const owl: Giant = {
  homes: { forest: coats.tawny, autumn: coats.bark, snow: coats.frost, jungle: coats.moss, savanna: coats.sandstone },
  suns: [
    [-150, 110],
    [-240, 92],
    [300, 110],
  ],
  foot: 346,
  waves: 'M-190 348l100-4 60 4-90 5Z M40 350l140-4 60 4-110 5Z M280 348l80-3 40 3-60 4Z',
  slopes: [
    {
      line: [
        [22, 86],
        [62, 77],
        [110, 74],
        [158, 77],
        [198, 86],
      ],
      depth: 24,
      size: 0.75,
    },
    {
      line: [
        [-170, 332],
        [-140, 308],
        [-96, 298],
        [-44, 296],
      ],
      depth: 26,
      size: 1.2,
    },
    {
      line: [
        [264, 296],
        [314, 298],
        [352, 308],
        [378, 332],
      ],
      depth: 26,
      size: 1.2,
    },
  ],
  clear: [
    [-52, 50, 24, 330],
    [196, 50, 272, 330],
  ],
  body(p, [dark, shade, mid, light, glint, belly, pale]) {
    // The rock it sits on.
    p.cut('#3a3648', 'M-184 346L-170 330-140 308-96 298 314 298 352 308 378 330 390 346Z');
    p.cut('#625c70', 'M-184 346L-170 330-140 308-96 298 20 298-40 312-60 326-110 330-130 346Z');
    p.cut(
      mid,
      'M-36 320L-50 240-44 176-28 124-22 52 8 74 24 85 110 75 196 85 212 74 242 52 248 124 264 176 270 240 256 320 220 334H0Z',
    );
    p.cut(shade, 'M110 75L196 85 212 74 242 52 248 124 264 176 270 240 256 320 220 334H150L170 250Z');
    p.cut(light, 'M-28 124L-22 52 8 74 24 85 70 79 40 100 0 108-10 140-32 180-44 176Z');
    p.cut(glint, 'M-26 104L-22 52 8 74 24 85 6 92-10 88Z');
    p.cut(dark, 'M242 52L246 104 232 96 214 88 212 74Z');
    // Its chest, in rows of feathers.
    p.cut(pale, 'M22 212L64 222 110 206 156 222 198 212 204 270 184 318 150 334H70L36 318 16 270Z');
    p.cut(belly, 'M22 212L64 222 110 206 130 214 116 260 84 310 88 334H70L36 318 16 270Z');
    for (let row = 0; row < 4; row++) {
      for (let x = 42 + (row % 2) * 17; x < 184; x += 34) {
        p.cut(
          x < 104 ? mix(mid, belly, 0.25) : mix(shade, pale, 0.15),
          'M-11-6L0 8 11-6 8-7 0 1-8-7Z',
          x,
          244 + row * 22,
        );
      }
    }
    // Wings folded at the sides.
    p.cut(shade, 'M-44 176L-50 240-40 300-26 330 4 318 24 274 30 226 14 196-14 178Z');
    p.cut(mid, 'M-44 176L-50 240-40 300-32 318-12 290 4 250 4 212-14 178Z');
    p.cut(light, 'M-44 176L-50 240-44 276-30 250-22 214-24 180Z');
    p.cut(dark, 'M264 176L270 240 260 300 246 330 216 318 196 274 190 226 206 196 234 178Z');
    p.cut(shade, 'M264 176L270 240 262 290 238 262 222 228 222 190 234 178Z');
    for (const [x, turn] of [
      [-10, 1],
      [230, -1],
    ]) {
      for (const y of [226, 252, 278]) p.cut(dark, 'M-20-4L-4 6 14-2 22 8 18 12 12 5-4 13-22 3Z', x, y, turn, 1);
    }
    // Face.
    for (const [x, turn] of [
      [60, 1],
      [160, -1],
    ]) {
      const c = p.stamp(x, 156, turn, 1);
      c(turn > 0 ? light : mid, 'M-62 4L-56-30-32-54 4-62 38-48 50-20 50 24 30 52-6 62-40 48Z');
      c(turn > 0 ? belly : pale, 'M-50 4L-44-24-24-42 4-48 30-36 40-14 40 20 22 42-6 49-32 38Z');
      c(turn > 0 ? pale : mix(pale, shade, 0.3), 'M-32 10L-26-14-8-26 16-22 28 0 22 24 2 34-20 28Z');
    }
    asleep(p, 60, 158, 1.25, '#25182c');
    asleep(p, 160, 158, 1.25, '#25182c');
    p.cut(mix(light, '#ffb04a', 0.5), 'M98 164L110 156 122 164 118 186 110 204 102 186Z');
    p.cut(mix(shade, '#a8502c', 0.5), 'M110 156L122 164 118 186 110 204Z');
    p.cut(glint, 'M88 104L110 148 132 104 124 98 110 126 96 98Z');
    // Claws.
    for (const x of [58, 78, 126, 146]) p.cut(mix(light, '#ffb04a', 0.5), 'M-9-8L0-14 9-8 8 6 0 14-8 6Z', x, 332);
  },
};
