import type { Print } from './print';

const OAK = 'M-12 0l6-48-36-40-8-4 9-14 40 31-4-42h14l2 36 24-21 7 11-31 43L20 0Z';
const LEAVES = 'M-81-12v-19h16v-14h44v-14h46v13h14v10h25v17h17v24H59v10H30v8h-46V12h-47v-8h-18Z';

function oak(p: Print, x: number, y: number, s: number, dark: string, light: string): void {
  const tree = p.stamp(x, y, s);
  tree(dark, OAK);
  p.cut(dark, LEAVES, x, y - 109 * s, s, s);
  p.cut(light, LEAVES, x - 13 * s, y - 135 * s, s * 0.9, s * 0.77);
  p.cut(light, LEAVES, x - 72 * s, y - 114 * s, s * 0.52, s * 0.49);
  p.cut(light, LEAVES, x + 52 * s, y - 106 * s, s * 0.39, s * 0.5);
}

function verge(p: Print, ink: string, count: number, plant: (x: number, y: number) => void): void {
  const phase = p.range(0, 6);
  const edge: [number, number][] = [[-2400, 282]];
  for (let x = -700; x <= 700; x += 10) edge.push([x, 447 - 0.21 * Math.abs(x) + 12 * Math.sin(x / 79 + phase)]);
  edge.push([1100, 282]);
  p.bank(ink, edge, (ground) => {
    for (let i = 0; i < count; i++) {
      const x = -607 + ((i + p.range(0.1, 0.9)) * 1136) / count;
      plant(x, ground(x));
    }
  });
}

export function meadow(p: Print): void {
  p.sky(
    p.tint('#3595ac', 'mountainSky', 0.76),
    p.tint('#fceeb0', 'horizon', 0.64),
    p.tint('#fff3c7', 'cloud'),
    '#fff6bf',
    -111,
    102,
    84,
  );
  p.ridge(p.tint('#6d9786', 'mountainHaze', 0.74), 236, 39);
  p.cut(
    p.tint('#33827b', 'pineRidge', 0.49),
    'M-2400 70l1871 128 194 22 346 111 161-43 118-87 123-3 124-90 568 11v429H-2400Z',
  );
  p.cut('#bfcb52', 'M-2400 270l1887-58 322 93 214 4 175-40 340 9 565 100v255H-2400Z');
  p.cut('#699b46', 'M-2400 222l1909-7 144 81 181 29 109 1 173-40 214-13-391 141-173 28-142-41-2024-12Z');
  p.cut('#4a9466', 'M-157 253l76 2 44-29 115 5 177-68 62 12 62 80-279 6-126 31Z');
  p.cut('#bdda59', 'M26 288l142-58 110-22 98 12-73 1-81 19Z');
  oak(p, 164, 295, 1.34, p.tint('#144948', 'caveLight', 0.77), '#378456');
  p.cut('#669d39', LEAVES, 110, 88, 0.97, 0.86);
  p.cut('#93b83a', LEAVES, 56, 123, 0.5, 0.49);
  p.cut('#497435', 'M76 296l78-15 37 2 94-23-60 33-74 8Z');
  p.cut('#225e47', 'M153 286l12-50-8-25 21 9 3 59 13 6Z');
  for (const left of [-424, -360, -302]) oak(p, left, 315, p.range(0.35, 0.65), '#285c4b', '#799a48');
  p.cut('#f9c836', 'M-2400 310l2065-3 274 64 295-100 866-1v474H-2400Z');
  p.cut('#ffefa7', 'M75 310l-92 35 71 19-177 80 22 57-121 2 43-82 177-55-39-21Z');
  p.cut(
    '#c77b24',
    'M-507 349l221-6 71 10 101 28-177-25Z M-227 437l281-73-28-14 55 17-201 76Z M97 359l225-68 335 28-356-3Z',
  );
  p.cut(
    p.tint('#16423b', 'caveShade', 0.66),
    'M-2400 0H-700l128 166 62 29 87 133 147 31 79 74 245 51 115-76 147-34 788-86v460H-2400Z',
  );
  p.cut('#e89724', 'M-310 302l91 12 88 37-39-5Z M97 359l244-68 82 22-36 6-52-13Z');
  p.cut('#ffec87', 'M-316 309l81 8 102 36-92-26Z M152 315l102-38 130-5-95 11Z');
  verge(p, p.tint('#132e31', 'caveMouth'), 74, (x, y) => {
    const s = p.range(0.28, 0.62) + (x > 129 || x < -291 ? 0.24 : 0);
    p.cut(p.tint('#224e39', 'haze', 0.48), 'M0 0v-30l-11-6 11-3v-22h5v33l16-9-3 9-13 9V0Z', x, y, s);
    p.cut('#f79b17', 'M-8-72l2-11 8 7 12-5-1 10 10 6-8 10-2 9-9-1-12 5-2-9-10-4 3-13Z', x, y, s);
    p.cut('#ffdd37', 'M-16-59l-5-13 10 3 3-11 8 7 10-4 1 10 7 4-12 1-18 7Z', x, y, s);
    p.block('#9f3921', x - 8 * s, y - 69 * s, 17 * s);
  });
}

const BOUGH =
  'M-86 11l13-16 21-7 4-11 22 2 9-8 35-4 10 10 27-4 6 14 21 3 10 15-22 8-24-3-13 9-24-2-12 8-23-9-14 3-16-8Z';

function aspen(p: Print, x: number, y: number, size: number, lean: number): void {
  const fork = p.stamp(x + lean * size * 0.39, y - 219 * size, size * (lean < 0 ? -1 : 1), size);
  fork(
    p.tint('#541c37', 'archShade', 0.77),
    'M-7 0l62-70 14-64 4 54 40-26-45 47L-5 24Z M0-53l-49-40-21-52 29 40 49 23Z',
  );
  fork('#ffcf7c', 'M-7 1l36-43-7 14Z');
  const trunk = p.stamp(x, y, size);
  trunk(p.tint('#692038', 'sandstoneRed', 0.72), `M-23 23L${lean - 14}-543h25L29 18Z`);
  trunk('#fff0ad', `M-21 5L${lean - 13}-543h15L14 12 0-5Z`);
  trunk('#efae64', `M5 9L${lean}-543h7L15 0Z`);
  for (let i = 0; i < 13; i++) {
    const up = 16 + i * 35;
    const left = -20 + ((lean + 8) * up) / 543;
    const width = 42 - (19 * up) / 543;
    const length = p.range(0.23, 0.54) * width;
    const sign = i % 2 ? 1 : -1;
    const mark = p.stamp(x + (left + (sign === 1 ? 0 : width)) * size, y - up * size, (sign * length) / 21, size);
    mark(p.tint('#6c2434', 'sandstoneRed', 0.69), 'M0 0v-8l13 1 8 5-9-1-3 3Z');
  }
}

export function birch(p: Print): void {
  p.sky(
    p.tint('#a54246', 'dusk', 0.61),
    p.tint('#ffe499', 'sunlight'),
    p.tint('#ffb54a', 'afterglow', 0.41),
    '#fff3b7',
    -49,
    136,
    68,
  );
  p.ridge('#e47835', 224, 41);
  p.ridge(p.tint('#b94132', 'sandstoneRim', 0.48), 248, 17);
  p.cut('#fb9f36', 'M-760 212l368 28 218 33 184-13 103-40 213-15 380 36v518H-760Z');
  for (const x of [-452, -344, -304, -182, -139, 71, 109, 175, 236, 362]) {
    const h = p.range(74, 152);
    p.block(p.tint('#9f3a30', 'sandstoneRust', 0.58), x, 308 - h, 7, h);
    p.cut('#ac3526', BOUGH, x, 305 - h, 0.61, 1.32);
    p.cut('#ed551a', BOUGH, x - 7, 289 - h, 0.53, 1.1);
  }
  p.cut('#bd4721', 'M-631 237l248-69 82 32 121 66 103 20 105-16 225-85 441 11v429H-631Z');
  p.cut('#f48420', 'M-619 234l337 0 157 55 89 6 158-42 317-44 172 269H-527Z');
  p.cut('#ffe484', 'M-106 282l124 9-30 20-47 9 74 9 95 39-98 59 38 73H-97l138-124-41-28-87-23 7-11 54-13Z');
  p.cut(
    p.tint('#722334', 'sandstoneRed', 0.85),
    'M-2400 50L-590 193-239 259-104 358-22 384-108 482H-2400Z M41 334l116-82 261-51 701-40v479H89l-16-190 70-68Z',
  );
  p.bank(
    p.tint('#401d31', 'archDepth'),
    [
      [-2400, 88],
      [-497, 245],
      [-352, 310],
      [-276, 308],
      [-169, 363],
      [-64, 420],
      [-4, 485],
      [81, 407],
      [159, 342],
      [241, 328],
      [319, 270],
      [1100, 115],
    ],
    (ground) => {
      for (const [x, w, lean] of [
        [-470, 1.45, 25],
        [-348, 0.87, -21],
        [-244, 1.11, 65],
        [137, 0.89, 57],
        [225, 1.34, 32],
        [322, 1.67, -34],
      ]) {
        aspen(p, x, ground(x), w, lean);
      }
      for (const x of [-424, -331, -175, 112, 222, 313]) {
        p.cut('#b73128', BOUGH, x, ground(x) - 10, 0.69, 0.95);
        p.cut('#fa6b1a', BOUGH, x + 18, ground(x) - 21, 0.41, 0.78);
      }
    },
  );
  for (const [x, y, size] of [
    [-436, 39, 2.1],
    [-219, 44, 1.11],
    [-190, 0, 1.5],
    [32, 9, 1.11],
    [163, 50, 1.35],
    [324, 34, 2.1],
  ]) {
    p.cut(p.tint('#8e2133', 'sandstoneRust', 0.7), BOUGH, x, y, size, 1.63);
    p.cut('#de381f', BOUGH, x + 7, y - 29, size * 1.14, 1.49);
    p.cut('#fa791c', BOUGH, x + 22, y - 45, size * 0.8, 1.3);
  }
  p.cut('#a02c24', 'M-339 321l107 7 121 73-64-25-30-22-65-1Z M63 428l65-58 105-29 97-58-32 47-123 38Z');
}

export function ancientForest(p: Print): void {
  const caveMouthInk = p.tint('#102330', 'caveMouth');
  p.sky(
    p.tint('#267975', 'desertSky', 0.77),
    p.tint('#f7e891', 'skylight'),
    p.tint('#83bd72', 'canopy', 0.49),
    '#fffbb2',
    31,
    176,
    63,
  );
  p.ridge(p.tint('#76a663', 'canopy', 0.41), 257, 33);
  p.cut(p.tint('#163334', 'cavern', 0.8), 'M-2400 0H-432V750H-2400Z M358 0H1100V750H358Z');
  for (const x of [-363, -242, -111, 143, 239, 373]) {
    p.block('#427150', x, 32, 31, 309);
    p.cut('#387252', BOUGH, x, 112, p.range(1.21, 1.7), 2.27);
  }
  p.cut('#83b546', 'M-571 235l251-35 247 103 91 5 123-39 141-24 409 15v391H-571Z');
  p.cut('#edd85a', 'M35 299l-59 24 96 24-106 56 148 77H-38l-60-79 130-52-90-31Z');
  p.cut('#35633b', 'M-566 167l202 37 159 56 148 111-193 91-116-26Z M29 408l86-51-12-52 48-25 190-94 260 334H155Z');
  for (const side of [-1, 1]) {
    const roots = p.stamp(side * (side > 0 ? 307 : 364), side > 0 ? 378 : 357, side, 1);
    roots(
      p.tint('#184444', 'caveShade', 0.82),
      'M-287 1l56-26 44-55 58-19 33-78-11-89-41-30-253-59-19-27 202-5 111 33 48-80h372v478H-273Z',
    );
    roots(caveMouthInk, 'M-266 64l35-31 87-42 56-61 34-103-27-70-80-48-131-42-31-90H1200V660H-263Z');
    roots(
      p.tint('#215050', 'caveLight', 0.73),
      'M-236-319l160 40 62 73 19 68-48 94-75 63 55-104 11-68-4-52-43-41Z M-241 67l132-53 59-45 54-13-60 55-88 38Z',
    );
    roots('#579146', 'M-268-28l67-74 55-36-17 40 40-24-47 47-53 23Z M-96-67l-5-53 27-69-9 70 11 8Z');
    roots('#85b447', 'M-274-25l54-60 46-19-40 39Z M-155-27l45-61-15 44-29 19-68 20Z');
  }
  for (const [x, y, k] of [
    [-258, 68, 1.5],
    [-117, 69, 1.05],
    [158, 38, 1.5],
    [277, 89, 1.1],
  ]) {
    p.cut('#24563e', BOUGH, x, y, k, k * 1.69);
    p.cut(p.tint('#183633', 'cavern', 0.83), BOUGH, x, y - 25, k * 1.18, k * 1.38);
  }
  p.cut('#c1dc66', 'M-125 311l79 12 23 10-44-11Z M81 339l73-48-33 33Z');
  p.cut('#539341', 'M-166 343l77 34 48 53-77-21Z M23 415l89-56 39-41-21 62-37 45Z');
  p.bank(
    caveMouthInk,
    [
      [-2400, 219],
      [-278, 312],
      [-184, 352],
      [-122, 372],
      [3, 459],
      [86, 429],
      [175, 376],
      [278, 335],
      [1100, 134],
    ],
    (ground) => {
      for (const x of [-231, -172, -157, -98, 112, 155, 199, 258]) {
        const fern = p.stamp(x, ground(x) + 6, p.range(0.52, 0.94));
        fern('#315d3c', 'M-8 0l-51-31 39 10-17-43 27 18-2-37 18 52 35-39-21 47 46-19-47 40Z');
        fern('#75a046', 'M-36-64l23 24 1 13Z M14-17l26-53-4 26Z');
      }
    },
  );
}

export function lavender(p: Print): void {
  p.sky(
    p.tint('#846aa5', 'mountainSky', 0.52),
    p.tint('#ffbd9d', 'horizon', 0.72),
    p.tint('#fed0bb', 'cloud'),
    '#ffe392',
    112,
    122,
    107,
  );
  p.ridge(p.tint('#ab6696', 'mountainHaze', 0.46), 253, 42);
  p.cut(
    p.tint('#75477c', 'pineRidge', 0.56),
    'M-2400 0H-574l124 122 90 2 79 51 59-2 137 64 123 71-163 112H-2400Z M-28 326l219-109 76-5 68-32 763-32v542H-51Z',
  );
  p.cut(p.tint('#3e3768', 'mountainShade', 0.7), 'M-2400 48l1809 33 107 141 247-3 286 110 310-85 745-20v499H-2400Z');
  p.cut('#ed928d', 'M-479 204l81 25 139 18 179 78-74-17-111-53-129-14Z M-21 313l118-65 128-17-90 22Z');
  for (const x of [118, 147, 164, 221, 248, 261]) {
    const h = p.range(72, 111);
    p.cut(p.tint('#292746', 'moonShade', 0.83), 'M-3 0v-23l-11-11 5-48 9-28 9 28 5 48-11 11V0Z', x, 307, 0.81, h / 110);
  }

  p.cut('#753969', 'M-442 281l136-19 83 11 109 49-36 33-333-37Z M106 316l54-30 137-33 170-2 4 87Z');
  p.cut('#d178a0', 'M-2400 274l1871-24 207 17 200 70 271-58 82 12 230-38 640 25v452H-2400Z');
  p.cut('#e88bb2', 'M-268 300l114 28 71 1 97-15 131-17 163 16-166-3-99 14-99 13-145-12Z');
  p.cut('#72386e', 'M-300 305l99 20 65 7-92 3Z M111 321l107-23 95 8-112 3Z');
  for (let i = -11; i < 11; i++) {
    const x = i * 58;
    const start = x * 0.17 - 11;
    const bend = x * 0.58 - 53;
    const end = x * 1.17 + 48;
    p.cut(i % 2 ? '#a34086' : '#7a377f', `M${start} 332Q${bend} 363 ${end} 492h-55Q${bend - 26} 363 ${start - 6} 332Z`);
  }
  p.cut('#efb19f', 'M-345 285l208 45 100-1 67 5-65 1-98-1Z M56 335l43-8 143-7-65 7Z');
  p.cut(
    p.tint('#412556', 'moonRim', 0.67),
    'M-2400 0H-702l118 214 110 35 128 65 165 51 122 99 278-79 166-69 718-64v485H-2400Z',
  );
  verge(p, p.tint('#201a37', 'nightForest'), 138, (x, y) => {
    const h = p.range(21, 68);
    p.block(p.tint('#322347', 'moonShade', 0.83), x, y - h, 3, h);
    p.cut('#b176c1', 'M-2 0v-3h-3v-6h2v-8h5v5h3v7H3v5Z', x + 1, y - h * 0.73, 0.76, h / 55);
  });
}
