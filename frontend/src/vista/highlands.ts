import { firs, type Print } from './print';

function summit(p: Print, x: number, y: number, size: number, dark: string, light: string, snow: string): void {
  const face = p.stamp(x, y, size);
  face(
    light,
    'M-421 306l85-62 56-23 42-46 33-14 40-43 44 14 67-77 9-22 34-33h25l51 82 32 14 45 63 27-9 23 7 28 44 70 42 39 15 83 48Z',
  );
  face(
    dark,
    'M-11 0h25l51 82 32 14 45 63 27-9 23 7 28 44 70 42 39 15 83 48H88l-55-41 19-4-58-73 8-20-24-45 21 5-23-56 17 10Z',
  );
  face(
    dark,
    'M-357 306l129-85 30-42 34-60 44 13-27 56 24-9-112 127Z M-153 305l42-51 26-11 43-82-9 69-49 76Z M83 304l-33-19-68-101 18 57Z',
  );
  face(
    snow,
    'M-260 198l50-36 45-45 44 14 64-76 9-22 37-34h25l52 82 30 14 34 47-42-34-27-5-26-31 6 36-32-53-16-9-18 25-42 76 1-27-36 55 6-31-69 61 19-39-29 10-19 19 29-56Z',
  );
  face(
    snow,
    'M-229 235l29-25-13 22-53 34Z M-110 213l55-82-13 43Z M134 171l35-22 24 6 29 47-36-27-3 15-12-19-16 21 3-17Z M-48 38l36-38-10 33-61 67Z',
  );
  face(
    snow,
    'M-137 143l29-30h12V98h12l16-18-12 35h-13v21h-14l-11 20Z M-59 61l16-35h14V12h13L-8-1H14l11 20h15v19h9l18 42-32-30-10-22-41-8Z',
  );
  face(dark, 'M-145 302l48-33 11-27h16v-24l31-31-12 35v19h-12v25l-26 19Z');
  face(light, 'M36 124l67 69 25-8 65 71-71-46-3 13Z M14 13l47 68-23-14Z');
}

export function peaks(p: Print): void {
  const foothillsInk = p.tint('#185173', 'foothills');
  const dawn = p.range(0, 1) < 0.48;
  const sunX = p.range(132, 171);
  const dark = dawn ? p.tint('#353965', 'mountainShade', 0.7) : p.tint('#183e68', 'mountainShade');
  const blue = dawn ? p.tint('#bd6882', 'mountainHaze', 0.46) : p.tint('#448fba', 'mountainHaze');
  const snow = dawn ? p.tint('#ffe4b2', 'snow', 0.45) : p.tint('#fffae5', 'snow');
  p.sky(
    dawn ? p.tint('#995179', 'dusk', 0.66) : p.tint('#1685a8', 'mountainSky'),
    dawn ? p.tint('#ffba6f', 'afterglow', 0.7) : p.tint('#aeecdf', 'horizon'),
    snow,
    '#fff2a1',
    sunX,
    p.range(75, 94),
    p.range(75, 87),
  );
  p.ridge(blue, 250, 59);
  for (const x of [-700, -330, 351, 650])
    summit(
      p,
      x,
      p.range(163, 201),
      0.77,
      blue,
      dawn ? p.tint('#f59d87', 'distantSnow', 0.42) : p.tint('#64bace', 'distantSnow'),
      snow,
    );
  const y = p.range(23, 66);
  summit(p, p.range(-118, -47), y, (352 - y) / 306, dark, blue, snow);
  firs(p, dark, -640, 560, 347, 55);
  p.water(339, dawn ? p.tint('#f29070', 'lake', 0.45) : p.tint('#4dcccf', 'lake'), dark, snow, sunX);
  const ink = p.tint('#10243d', 'forest');
  p.cut(p.tint('#afd9d7', 'lakeGlint'), 'M-89 340h293l-71 4H4Z M-20 354H91l-17 4h-98Z');
  p.cut(foothillsInk, 'M-2400 70l1987 184 167 57 220 49-207 11-402 65-1765 51Z M116 374l137-39 121-79 724-37v280Z');
  firs(p, foothillsInk, -600, -242, 330, 93);
  firs(p, foothillsInk, 257, 610, 356, 124);
  p.cut(
    ink,
    'M-2400 0H-703l120 122 127 89 98 105 93 24 41 41 253 66 138 299H-2400Z M68 440l119-39 66-12 77-50 771-117v527H-300Z',
  );
  p.cut(p.tint('#1b3653', 'rockShade'), 'M-472 245l65-14 81 25 43 4 72 38 29 1 43 16-22 38-48 12-13 33 44 31-228 4Z');
  p.cut(p.tint('#457da0', 'rockLight'), 'M-420 242l93 13 54 4 79 32 49 6 24 11-41 15-111-6-88-29Z');
  p.cut(snow, 'M-420 231l143 19 81 34 61 10 18 12-63-8-52-23-54-9-24 4Z');
  p.cut(ink, 'M-357 291l149 24 73 4-19 18-61 20-14 36 44 24 177 46-470 84Z');
  p.cut(p.tint('#1e415b', 'ledge'), 'M-321 341l92 2 17 10-48 4-14 33 83 21-62-8-60-29Z');
  p.cut(ink, 'M-133 479l270-53 77-46 60-7 53-38 141-13v373H-133Z');
  firs(p, ink, -552, -372, 311, 258);
  p.cut(ink, 'M-574 185l145 45 63 13 19 80-56 39-129-25Z');
  firs(p, ink, -375, -277, 257, 93);
  p.cut(ink, 'M-400 233l76 10 54 7-14 3-36-3-14 8-66-5Z');
  firs(p, ink, 251, 492, 389, 212);
  p.cut(p.tint('#295575', 'ridge'), 'M-334 277l114 28 76 8-52 7-51-7-76-20Z M-317 329l96 10-26 8-43-5Z');
  p.cut(ink, 'M173 398l76-39 53 4 55-32 58 2v107H173Z');
}

export function taiga(p: Print): void {
  const auroraRayInk = p.tint('#94fff212', 'auroraRay');
  const ink = p.tint('#101a32', 'nightForest');
  const violet = p.range(0, 1) < 0.4;
  const glow = violet ? p.tint('#f7a4fd', 'aurora', 0.5) : p.tint('#76ffce', 'aurora');
  const x = p.range(-82, -54);
  p.sky(
    p.tint('#121938', 'night'),
    violet ? p.tint('#ad63af', 'polarSky', 0.6) : p.tint('#248990', 'polarSky'),
    '#ffffff00',
    '#ffefc1',
    x,
    156,
    60,
  );
  // Curtains of light fold back on themselves above the tree line.
  const shift = p.range(-31, 18);
  p.cut(
    p.wash(0, 238, p.tint('#00ecde00', 'auroraGreen'), glow),
    'M-796-80H315L112 91 62 105-9 83-73 68-177 93-303 200-466 249Z',
    shift,
  );
  p.cut(
    p.wash(-12, 187, p.tint('#336cae00', 'auroraBlue'), glow),
    'M-60-15L543-62 419 82 243 172 106 207 156 136 89 145-23 65Z',
    shift,
  );
  p.cut(
    p.wash(-24, 141, p.tint('#397ec900', 'auroraViolet'), glow),
    'M139-73H512L361 37 178 83 89 145 116 101 218 49 252 17Z',
    shift,
  );
  for (let i = 0; i < 118; i++) {
    const left = p.range(-563, 421);
    p.block(auroraRayInk, left, 0, p.range(1, 10), p.range(17, 97));
  }
  p.cut(
    p.wash(0, 164, p.tint('#1ad1d700', 'auroraVeil'), glow + '90'),
    'M-690-91H-36l-96 94-122 110-71 65-102 44 128-99 52-55-225 91Z',
    shift,
  );
  p.ridge(violet ? p.tint('#7753a2', 'farPines', 0.55) : p.tint('#359895', 'farPines'), 258, 39);
  p.ridge(violet ? p.tint('#473c81', 'pineRidge', 0.65) : p.tint('#19617a', 'pineRidge'), 293, 34);
  const forest = violet ? p.tint('#252456', 'treeLine', 0.7) : p.tint('#133758', 'treeLine');
  firs(p, forest, -940, 690, 337, 72);
  p.water(334, violet ? p.tint('#b66ab9', 'northernLake', 0.57) : p.tint('#2ec7b3', 'northernLake'), ink, glow, x);
  p.cut(forest, 'M-2400 54l1850 192 147 56 275 54-254 5-30 47-1988-2Z M41 354l231-65 819-57v168Z');
  firs(p, forest, 167, 588, 335, 117);
  firs(p, forest, -511, -237, 347, 94);
  p.cut(ink, 'M-2400 0H-721l229 230 82 83 240 86 237 73 53 273H-2400Z M-218 500l319-112 243-33 765-117v506H-218Z');
  p.cut(forest, 'M-301 285l127 37 34 5 83 29-134 5-49 14-83 8Z M189 306L82 336l-12 11 102-6 153 38 21-86Z');
  p.cut(
    ink,
    'M-551 207l108 66 137 30 55 38 66 12 4 27 89 9 16 24-193 10-141-13Z M14 399l126-21 7-15 77-17 145-2 49 33-109 34Z',
  );
  p.cut(p.tint('#18213b', 'moonShade'), 'M-374 372l95 17 99-2 128 10-129 10 72 9 153 13-65 35-277-27Z');
  firs(p, ink, -490, -225, 395, 267);
  firs(p, ink, -224, -123, 413, 136);
  firs(p, ink, 115, 231, 390, 154);
  firs(p, ink, 234, 564, 382, 330);
  p.cut(ink, 'M-52 425l70-26 139-23 27-21 126-8 71-45 349 19v203H-125Z');
  p.cut(p.tint('#293353', 'moonRim'), 'M61 414l72-27 79-19-32 19-9 5-66 16Z');
  p.cut(glow, 'M71 408l73-25 79-17-23 9-51 12-33 14Z M-329 395l44 7 63 1-59 6Z');
}

const BOUGH = 'M0 0l38-43 50-16 31-35 22 2 38-42 101-26-48 49-45 9-33 44-37 7-42 52-57 29Z';
const BLOOM = 'M-63 2v-18h14v-14h26v-12h34v9h24v13h19v10h15v23H51v10H17v9h-29v-7h-29V15h-31V2Z';

export function cherry(p: Print): void {
  const ink = p.tint('#38213f', 'silhouette', 0.79);
  const sunX = p.range(-69, -58);
  p.sky(
    p.tint('#e37e99', 'dusk', 0.42),
    p.tint('#ffe1b3', 'horizon', 0.62),
    p.tint('#ffe8d1', 'cloud', 0.6),
    '#fff1be',
    sunX,
    125,
    94,
  );
  p.ridge(p.tint('#ef8a81', 'distantSnow', 0.35), 265, 26);
  summit(p, -254, 135, 0.77, p.tint('#975388', 'mountainHaze', 0.47), '#be6895', '#ffe6cc');
  p.ridge(p.tint('#90507d', 'rockLight', 0.41), 308, 22);
  p.water(324, p.tint('#ffb296', 'lakeGlint', 0.51), p.tint('#a65081', 'pineRidge', 0.46), '#ffe7a9', sunX);
  p.cut('#944474', 'M-15 354l73-38 11-55-41-13-9-37 63-14 59-5 22-23 42-11 49 3 35-41 126-22 53 302Z');
  p.cut(p.tint('#662d57', 'ridge', 0.56), 'M20 221l58-14 101 4 39-28 64-7 166 57-103 112-275-4 16-51-53-17Z');
  p.cut(p.tint('#45224b', 'archFace', 0.84), 'M42 255l43-8 56 6 37-21-19 47 5 17 37 41-92 18-86-1 48-38 12-40Z');
  p.cut('#e96589', 'M6 219l15-19 86-25 43 2 49-33 80-10-28 19-44 17-39 24-96 5-28 19Z');
  p.cut('#ffacaa', 'M1 212l27-19 80-22 44 2 43-27-24 29-23 7-65 7-33 20Z');
  p.cut(
    p.tint('#4e264d', 'archShade', 0.67),
    'M153 187l-30-46-53-17-12-37 18 21 45 12-7-33 21 36 19 10 20-50 11-6-4 37 61-28-28 31-32 19-9 24 11 20Z',
  );
  p.cut(
    ink,
    'M-2400 0H-704L-605 74l31 90 81 44 107 88 224 80 275 100 19 274H-2400Z M-187 521l299-111 153-71 65-86 775-97v591H-187Z',
  );
  p.cut(ink, BOUGH, 479, 255, -0.83, 0.95);
  p.cut(ink, BOUGH, -620, 217, 1.43, 1.2);
  p.cut(ink, 'M254 371l77-174-39-65 7-109 13 83 31 27L374-8H484L368 207l-14 111Z');
  for (const [x, y, s] of [
    [-528, 91, 2.1],
    [-384, 74, 1.46],
    [-325, 18, 1.48],
    [-218, 3, 0.58],
    [77, 76, 0.74],
    [172, 47, 1.32],
    [247, 80, 0.72],
    [346, 48, 1.65],
    [407, 142, 1.44],
  ]) {
    p.cut('#a03767', BLOOM, x, y, s);
    for (let i = 0; i < 16; i++) {
      p.cut(
        i < 8 ? '#ef5c89' : '#ffb3af',
        BLOOM,
        x + p.range(-45, 44) * s,
        y + p.range(-22, 7) * s,
        s * p.range(0.23, 0.59),
      );
    }
  }
  p.cut('#6d315b', 'M-531 272l155 33 125 46 36 23-131-40-77-33Z M136 425l88-80 49-13 81-102-21 68-46 56Z');
  p.cut('#9a3865', 'M-435 295l80 20 57 23-69-16Z M180 384l63-37 66-31-32 31Z');
  p.cut('#f37892', 'M52 186l81-14 29-8 39-2-26 14-37 9Z');
  p.cut('#59304f', 'M100 178l40-8 17-11 20 1 18 2-17 5-24 8Z');
  p.cut('#c4517e', 'M15 242l37-14 60 6 46-15-17 16-53 6Z M63 314l43-19 31 1-32 6-29 16Z');
  p.cut('#ffd8b6', 'M-132 368l40 2 36-4 30 5-22 5-67 1Z M16 358l74 3 62-4-55 12-50-6Z');
}
