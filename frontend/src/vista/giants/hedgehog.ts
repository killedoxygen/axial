import { type Giant } from '../scene';
import { plants } from '../plants';
import { asleep, heightAt, mix, type Point } from '../shapes';
import { coats } from './coats';

const BACK: readonly Point[] = [
  [-176, 300],
  [-168, 250],
  [-130, 204],
  [-76, 168],
  [-14, 148],
  [60, 140],
  [134, 146],
  [196, 170],
  [246, 208],
  [280, 256],
  [296, 310],
];
const CLEARING = [-22, 142];

/** What stands on its back is the forest. */
export const hedgehog: Giant = {
  ground: 'dry',
  homes: { autumn: coats.tawny, forest: coats.bark, snow: coats.stone },
  suns: [
    [-210, 100],
    [-280, 130],
    [280, 84],
  ],
  foot: 344,
  waves: '',
  slopes: [
    {
      line: [
        [-26, 153],
        [14, 145],
        [60, 141],
        [106, 143],
        [146, 151],
      ],
      depth: 30,
    },
  ],
  body(p, [dark, shade, mid, light, glint, belly, pale], { leaf, turf }) {
    const spine = (x: number, y: number, size: number, ink: string): void =>
      p.lean(x, y, (x - 50) / 250, () => plants.fir.draw(p, 0, 0, size, [ink, ink, ink], ink));
    for (let x = -172; x < 292; x += 11) {
      if (x > CLEARING[0] - 12 && x < CLEARING[1] + 12) continue;
      spine(x, heightAt(BACK, x) + 16, p.range(0.5, 0.68), mix(leaf[0], '#14202c', p.range(0, 0.3)));
    }
    p.cut(
      mix(leaf[0], '#14202c', 0.35),
      'M-170 344L-176 300-168 250-130 204-76 168-14 148 60 140 134 146 196 170 246 208 280 256 296 310 292 344Z',
    );
    // Row after row, each in front of the last and a little brighter to the light.
    for (let row = 0; row < 7; row++) {
      for (let x = -168 + (row % 2) * 9; x < 288; x += 19) {
        const y = heightAt(BACK, x) + 46 + row * 25 + p.range(-5, 5);
        if (y > 340 || (x > CLEARING[0] - 6 && x < CLEARING[1] + 6 && row < 1)) continue;
        const sun = Math.max(0, 1.1 - (x + 170) / 330 - row * 0.1);
        spine(x, y, p.range(0.42, 0.54), mix(mix(leaf[0], leaf[1], p.range(0.1, 0.9)), leaf[2], sun * p.range(0.4, 1)));
      }
    }
    p.cut(turf[0], 'M-190 344L-150 334-60 340 60 332 170 340 260 332 306 344Z');
    p.cut(dark, 'M-150 250L-166 226-190 222-202 240-192 262-160 270Z');
    p.cut(mid, 'M-322 320L-286 300-244 272-206 246-168 240-140 262-128 300-134 344H-262L-300 338Z');
    p.cut(shade, 'M-168 240L-140 262-128 300-134 344H-196L-168 312-162 274Z');
    p.cut(light, 'M-322 320L-286 300-244 272-206 246-168 240-172 258-204 270-240 292-280 312Z');
    p.cut(glint, 'M-300 306L-286 300-244 272-206 246-186 243-214 262-250 286Z');
    p.cut(belly, 'M-322 322L-270 318-222 322-190 314-176 330-180 344H-262L-300 338Z');
    p.cut(pale, 'M-310 332L-250 334-182 336-180 344H-262L-300 338Z');
    p.cut('#1a1522', 'M-334 316L-326 306-312 306-304 316-312 328-326 328Z');
    p.cut(light, 'M-176 250L-164 228-144 226-134 244-142 266-162 270Z');
    p.cut(shade, 'M-166 252L-158 236-146 236-142 248-148 262-160 262Z');
    asleep(p, -222, 290, 0.95, '#25172a');
    p.cut(dark, 'M-238 344L-232 334-206 332-192 344Z M-130 344L-118 332-90 332-78 344Z');
  },
};
