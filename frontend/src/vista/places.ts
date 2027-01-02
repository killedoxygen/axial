import type { PlantName } from './plants';
import type { Print } from './print';
import { mix, type Point, type Tones } from './shapes';

type Sky = readonly [top: string, horizon: string];
export interface Place {
  skies: readonly Sky[];
  cloud: string;
  far: 'hills' | 'peaks' | 'mesas' | 'woods' | 'cavern';
  haze: string;
  floor: 'water' | 'snow' | 'sand' | 'grass' | 'lava';
  turf: Tones;
  leaf: Tones;
  wood: string;
  /** What grows, the common ones first, and what stands out above it. */
  plants: readonly PlantName[];
  tall: PlantName;
  shore: readonly [near: string, behind: string];
  lands: readonly Land[];
  edge: readonly PlantName[];
  foam: string;
  /** What drifts through the air. */
  air?: readonly string[];
}

const PINK: Tones = ['#b2487f', '#ee7fa4', '#ffc4c9'];
const meadow: Tones = ['#1d4a3c', '#3f8a4b', '#a5cf5c'];

export const places = {
  forest: {
    skies: [
      ['#3a5f88', '#ffc07a'],
      ['#2c7486', '#ffdf9c'],
      ['#4b4d84', '#f4a78e'],
    ],
    cloud: '#ffe3b0',
    far: 'hills',
    haze: '#8d7f93',
    floor: 'water',
    turf: meadow,
    leaf: ['#1d4a3c', '#3c8048', '#8fbf55'],
    wood: '#4a2c34',
    plants: ['fir', 'fir', 'oak'],
    tall: 'fir',
    shore: ['#101f2a', '#16303c'],
    lands: ['cove', 'pines', 'bough'],
    edge: ['fir'],
    foam: '#fff0cf',
  },
  autumn: {
    skies: [
      ['#4a5a86', '#ffb36e'],
      ['#3c7a86', '#ffd590'],
      ['#6a4a78', '#ff9f78'],
    ],
    cloud: '#ffdcae',
    far: 'woods',
    haze: '#a8707a',
    floor: 'water',
    turf: ['#5b3230', '#a3602e', '#eab04a'],
    leaf: ['#932f2a', '#df6130', '#ffad4b'],
    wood: '#4a2c34',
    plants: ['birch', 'oak', 'birch'],
    tall: 'oak',
    shore: ['#1a1c28', '#33263a'],
    lands: ['bough', 'cove', 'pines'],
    edge: ['oak', 'fir'],
    foam: '#ffe9c8',
    air: ['#df6130', '#ffad4b'],
  },
  snow: {
    skies: [
      ['#33507f', '#f3b6a0'],
      ['#2f6f8f', '#d9ead8'],
      ['#4a4a82', '#eaa7b0'],
    ],
    cloud: '#ffdcc4',
    far: 'peaks',
    haze: '#8d86a8',
    floor: 'snow',
    turf: ['#8fb0cc', '#b9d0e0', '#f6f8f4'],
    leaf: ['#235060', '#3b7480', '#f6f8f4'],
    wood: '#4a3340',
    plants: ['frosted', 'fir', 'frosted'],
    tall: 'frosted',
    shore: ['#111f2c', '#1b3448'],
    lands: ['pines', 'cove', 'bough'],
    edge: ['fir'],
    foam: '#eef3f3',
    air: ['#ffffff'],
  },
  ice: {
    skies: [
      ['#2c5c8a', '#bfe6e0'],
      ['#3c4c86', '#f0b9b4'],
      ['#256a86', '#f4dcb0'],
    ],
    cloud: '#e8f2ec',
    far: 'peaks',
    haze: '#7f9dbd',
    floor: 'water',
    turf: ['#7fb0cf', '#b5d8e6', '#f4fbf8'],
    leaf: ['#2a5a70', '#4c8798', '#f4fbf8'],
    wood: '#4a3340',
    plants: ['shard', 'frosted'],
    tall: 'shard',
    shore: ['#0f2030', '#1a3a52'],
    lands: ['cove', 'reeds', 'bough'],
    edge: ['fir'],
    foam: '#f2fbf6',
    air: ['#ffffff'],
  },
  cherry: {
    skies: [
      ['#5b4a86', '#ffb9a0'],
      ['#4f6f9c', '#ffd3c0'],
      ['#7a4a80', '#ff9f98'],
    ],
    cloud: '#ffdcd2',
    far: 'hills',
    haze: '#a87f9f',
    floor: 'water',
    turf: ['#24443f', '#4c8a55', '#a6c95c'],
    leaf: PINK,
    wood: '#4b2c44',
    plants: ['blossom'],
    tall: 'blossom',
    shore: ['#1a1a2c', '#33264a'],
    lands: ['bough', 'reeds', 'cove'],
    edge: ['blossom'],
    foam: '#ffe6d8',
    air: ['#ee7fa4', '#ffc4c9'],
  },
  mushroom: {
    skies: [
      ['#4a4378', '#e9b3a8'],
      ['#3f5a86', '#f2c9b0'],
      ['#5a3a70', '#f08f8c'],
    ],
    cloud: '#f7d6c8',
    far: 'hills',
    haze: '#8f7aa0',
    floor: 'water',
    turf: ['#2c2447', '#5c4a78', '#a98bb0'],
    leaf: ['#3a2c5c', '#70497a', '#a06a8c'],
    wood: '#3a2139',
    plants: ['redcap', 'browncap', 'redcap'],
    tall: 'redcap',
    shore: ['#171a30', '#2c2850'],
    lands: ['reeds', 'bough', 'cove'],
    edge: ['reed', 'reed', 'redcap'],
    foam: '#ffe3cc',
  },
  jungle: {
    skies: [
      ['#2a7a74', '#e6e59a'],
      ['#2f6a86', '#f7d596'],
      ['#1f6a5c', '#b9dc92'],
    ],
    cloud: '#f2f0c0',
    far: 'woods',
    haze: '#5a9a86',
    floor: 'water',
    turf: ['#16433a', '#2f8050', '#9bd060'],
    leaf: ['#1b5544', '#3c9a55', '#a9d860'],
    wood: '#4a3430',
    plants: ['jungle', 'bamboo', 'palm'],
    tall: 'jungle',
    shore: ['#0e2226', '#15383a'],
    lands: ['reeds', 'cove', 'bough'],
    edge: ['bamboo', 'palm', 'reed'],
    foam: '#f2fbd8',
  },
  coast: {
    skies: [
      ['#2f86a8', '#ffe6a8'],
      ['#3a6a9c', '#ffc08a'],
      ['#5a5494', '#ffab8c'],
    ],
    cloud: '#fff2cc',
    far: 'hills',
    haze: '#6f9db0',
    floor: 'water',
    turf: ['#b07a4c', '#e5bb76', '#ffe8ac'],
    leaf: ['#1f5a4c', '#3f9a5c', '#a8d468'],
    wood: '#6a4038',
    plants: ['palm', 'scrub', 'palm'],
    tall: 'palm',
    shore: ['#12222e', '#1c3c48'],
    lands: ['dunes', 'cove', 'reeds'],
    edge: ['palm'],
    foam: '#fff6dc',
  },
  savanna: {
    skies: [
      ['#7a4a5c', '#ffb65c'],
      ['#3f7c8a', '#ffe08c'],
      ['#5c4a78', '#ff9a62'],
    ],
    cloud: '#ffe0a8',
    far: 'mesas',
    haze: '#c98a60',
    floor: 'grass',
    turf: ['#6b4a2e', '#b58a3e', '#ecd070'],
    leaf: ['#4a5a2c', '#86923c', '#cdc558'],
    wood: '#4a2f30',
    plants: ['acacia', 'scrub', 'acacia'],
    tall: 'acacia',
    shore: ['#221c24', '#40293a'],
    lands: ['dunes', 'bough', 'pines'],
    edge: ['acacia', 'scrub'],
    foam: '#ffe9b0',
  },
  desert: {
    skies: [
      ['#2f7c8c', '#ffcf85'],
      ['#8a4460', '#ffb060'],
      ['#4c5c90', '#ffc49a'],
    ],
    cloud: '#fff0b6',
    far: 'mesas',
    haze: '#d98a5c',
    floor: 'sand',
    turf: ['#a5542f', '#e59a50', '#ffd892'],
    leaf: ['#1f4f4a', '#3f7c5a', '#5fa66a'],
    wood: '#6a3434',
    plants: ['cactus', 'scrub', 'cactus'],
    tall: 'cactus',
    shore: ['#241a26', '#4a2a38'],
    lands: ['dunes', 'bough', 'pines'],
    edge: ['cactus'],
    foam: '#ffe9b0',
  },
  nether: {
    skies: [
      ['#2a1226', '#d8482c'],
      ['#1f1430', '#c23a3c'],
      ['#331020', '#e8622c'],
    ],
    cloud: '#7a2030',
    far: 'cavern',
    haze: '#9a2c2c',
    floor: 'lava',
    turf: ['#4a1020', '#8a1f2c', '#d8402f'],
    leaf: ['#6a1526', '#b4212f', '#ef4a3a'],
    wood: '#2c1626',
    plants: ['crimson', 'column', 'crimson'],
    tall: 'column',
    shore: ['#1a0e1a', '#3a1426'],
    lands: ['cave'],
    edge: ['crimson', 'column'],
    foam: '#fff0a8',
    air: ['#ffd76a'],
  },
} satisfies Record<string, Place>;
export type PlaceName = keyof typeof places;

/** The ground in front, which the page grows out of: its edge, and the slope behind it. Each as x, y, x, y. */
const LANDS = {
  cove: [
    [-2400, 60, -760, 150, -640, 250, -520, 330, -420, 410, -240, 462, 40, 486, 260, 452, 380, 430, 1150, 380],
    [
      -2400, 0, -690, 0, -646, 92, -554, 156, -526, 248, -444, 308, -394, 382, -256, 428, -92, 458, 138, 436, 288, 386,
      364, 362, 1064, 322,
    ],
  ],
  pines: [
    [-2400, 120, -700, 250, -560, 330, -470, 372, -330, 408, -150, 446, 80, 462, 250, 440, 1150, 390],
    [
      -2400, 90, -720, 170, -600, 262, -500, 318, -430, 372, -280, 404, -90, 430, 110, 440, 270, 418, 420, 390, 1150,
      340,
    ],
  ],
  bough: [
    [-2400, 180, -720, 280, -560, 372, -400, 426, -200, 452, 60, 470, 230, 446, 360, 418, 1150, 360],
    [
      -2400, 120, -740, 210, -610, 300, -520, 352, -440, 404, -250, 430, -60, 446, 130, 446, 260, 412, 340, 390, 440,
      376, 1150, 320,
    ],
  ],
  reeds: [
    [-2400, 160, -700, 300, -540, 384, -380, 420, -160, 444, 90, 458, 330, 430, 1150, 400],
    [-2400, 130, -720, 250, -580, 342, -460, 388, -300, 408, -100, 424, 140, 430, 360, 398, 1150, 360],
  ],
  cave: [
    [-2400, 40, -640, 200, -560, 300, -470, 388, -300, 436, -80, 452, 130, 468, 310, 434, 420, 410, 1150, 350],
    [
      -2400, 0, -560, 0, -540, 110, -566, 200, -526, 290, -480, 350, -420, 396, -290, 424, -100, 440, 130, 420, 280,
      390, 340, 370, 1100, 320,
    ],
  ],
  dunes: [
    [-2400, 200, -740, 300, -580, 372, -360, 428, -120, 448, 120, 440, 330, 414, 1150, 360],
    [-2400, 150, -760, 250, -640, 300, -540, 356, -400, 396, -200, 412, 40, 408, 240, 394, 420, 370, 1150, 310],
  ],
};
type Land = keyof typeof LANDS;
export const land = (name: Land): Point[][] =>
  LANDS[name].map((line) => line.flatMap((x, i): Point[] => (i % 2 ? [] : [[x, line[i + 1]]])));

/** What lies behind the giant, the nearest first. */
export function distance(p: Print, place: Place): void {
  const haze = p.tint(place.haze, 'mountainHaze', 0.4);
  const far = mix(haze, p.tint(place.skies[0][1], 'afterglow', 0.4), 0.4);
  const spread = (step: number, each: (x: number) => void): void => {
    for (let x = -2500; x < 2500; x += step * p.range(0.6, 1.5)) each(x);
  };
  if (place.far === 'hills') {
    p.ridge(haze, 296, 20);
    p.ridge(far, 270, 22);
  } else if (place.far === 'peaks') {
    const snow = p.tint('#e9dbe0', 'snow', 0.3);
    spread(210, (x) => {
      const h = p.range(70, 165);
      const w = h * p.range(1.1, 1.5);
      const top = 330 - h;
      p.cut(
        snow,
        `M${x} ${top}l${w * 0.3} ${h * 0.3}-${w * 0.12}-${h * 0.05}-${w * 0.1} ${h * 0.1}-${w * 0.12}-${h * 0.09}-${w * 0.1} ${h * 0.08}-${w * 0.13}-${h * 0.07}Z`,
      );
      p.cut(
        haze,
        `M${x} ${top}L${x + w * 0.4} ${top + h * 0.4} ${x + w * 0.62} ${top + h * 0.5} ${x + w} 345H${x - w}L${x - w * 0.5} ${top + h * 0.52}Z`,
      );
    });
  } else if (place.far === 'mesas') {
    spread(330, (x) => {
      const [h, w] = [p.range(38, 105), p.range(34, 90)];
      p.cut(
        haze,
        `M${x - w * 1.5} 345L${x - w} ${322 - h * 0.35} ${x - w * 0.9} ${322 - h}H${x + w * 0.8}L${x + w} ${322 - h * 0.3} ${x + w * 1.7} 345Z`,
      );
    });
    p.ridge(far, 306, 10);
  } else if (place.far === 'woods') {
    for (const [ink, base, low, high] of [
      [haze, 318, 26, 60],
      [far, 300, 40, 84],
    ] as const) {
      spread(46, (x) => {
        const [h, w] = [p.range(low, high), p.range(26, 52)];
        p.cut(
          ink,
          `M${x - 3} 345V${base - h * 0.5}H${x - w}V${base - h * 0.72}H${x - w * 0.7}V${base - h}H${x + w * 0.5}V${base - h * 0.8}H${x + w * 0.9}V${base - h * 0.45}H${x + 4}V345Z`,
        );
      });
      p.block(ink, -2600, base - 8, 5200, 50);
    }
  } else {
    for (let x = -2300 + p.range(0, 200); x < 1600; x += p.range(330, 640)) {
      const w = p.range(16, 30);
      p.block('#fff0a8', x + w * 0.3, 40, w * 0.28, 300);
      p.cut('#ffb648', `M${x} 40h${w}l4 300h-${w + 8}Z`);
    }
    spread(150, (x) => {
      const [h, w] = [p.range(50, 130), p.range(18, 44)];
      p.cut(
        p.tint('#9a2c2c', 'ash', 0.2),
        `M${x - w * 2} 345L${x - w} ${330 - h * 0.5} ${x - w * 0.5} ${330 - h}H${x + w * 0.5}L${x + w} ${330 - h * 0.4} ${x + w * 2.2} 345Z`,
      );
    });
    let roof = 'M2600-10H-2600V60';
    for (let x = -2600; x < 2600; x += p.range(60, 130)) roof += `L${x} ${p.range(36, 110)}`;
    p.cut('#7a2030', roof + 'L2600 60Z');
  }
}

/** What the giant lies on, the nearest first. */
export function floor(p: Print, place: Place, [top, horizon]: Sky, sun: number, wet: boolean): void {
  const spots = (count: number, ink: string, low: number, high: number, x = p.range): void => {
    for (let i = 0; i < count; i++)
      p.block(ink, x.call(p, -1500, 1300), p.range(330, 470), p.range(low, high), p.range(1.5, 4));
  };
  if (wet && place.floor === 'water') {
    const shine = p.tint('#ffe2a4', 'lakeGlint', 0.4);
    for (let d = 0; d < 145; d += p.range(3, 10)) {
      const w = p.range(18, 83) * (1 - d / 220);
      p.block(shine, sun + p.range(-22, 22) - w / 2, 324 + d, w, p.range(2, 6));
    }
    spots(130, '#fff4d943', 9, 81);
    p.block(
      p.wash(322, 490, p.tint(mix(horizon, top, 0.3), 'lake', 0.35), p.tint(mix(top, '#0c2c44', 0.72), 'deepSea', 0.5)),
      -2600,
      322,
      5200,
      440,
    );
    return;
  }
  if (wet) {
    spots(70, '#ffd76a', 14, 90);
    spots(34, '#fff3b0', 14, 70);
    p.block(p.wash(322, 470, '#ff9a35', '#b92d24'), -2600, 322, 5200, 440);
    return;
  }
  const [low, mid, high] = soil(p, place);
  for (let i = 0; i < 16; i++) {
    const [x, y, w] = [p.range(-1700, 1200), p.range(338, 440), p.range(180, 460)];
    p.cut(
      i % 3 ? high : low,
      `M${x} ${y}l${w * 0.3}-${p.range(4, 12)} ${w * 0.4} 4 ${w * 0.3} ${p.range(3, 9)}-${w * 0.35} ${p.range(4, 10)}-${w * 0.4}-2Z`,
    );
  }
  p.cut(mid, 'M-2600 322L-1500 308-900 320-420 310-140 318 180 308 460 318 900 304 1500 318 2600 308V760H-2600Z');
}

const soil = (p: Print, { floor, turf, shore }: Place): string[] =>
  (floor === 'snow'
    ? ['#a9c0d6', '#cbd9e4', '#eff4f3']
    : floor === 'sand'
      ? ['#cf7c48', '#f0a862', '#ffd595']
      : [mix(turf[1], shore[1], 0.45), mix(turf[1], shore[1], 0.18), mix(mix(turf[1], turf[2], 0.5), shore[1], 0.1)]
  ).map((ink) => p.tint(ink, 'snow', 0.12));

/** The ground a giant has sunk into, and its shadow. */
export function drifts(p: Print, place: Place, foot: number): void {
  const [low, mid, high] = soil(p, place);
  p.cut(
    mid,
    `M-420 ${foot + 30}L-360 ${foot + 2}-160 ${foot + 5} 60 ${foot + 3} 260 ${foot + 6} 380 ${foot + 2} 440 ${foot + 30} 40 ${foot + 44}Z`,
  );
  for (let x = -350; x < 390; x += p.range(50, 110)) {
    const [w, h, y] = [p.range(90, 190), p.range(8, 20), foot + p.range(4, 12)];
    p.cut(
      mid,
      `M${x - w / 2} ${y + 8}L${x - w * 0.3} ${y - h * 0.7} ${x} ${y - h} ${x + w * 0.34} ${y - h * 0.5} ${x + w / 2} ${y + 8} ${x} ${y + 22}Z`,
    );
    p.cut(high, `M${x - w * 0.42} ${y}L${x - w * 0.3} ${y - h * 0.7} ${x} ${y - h} ${x + w * 0.1} ${y - h * 0.5}Z`);
  }
  p.behind(() =>
    p.cut(
      low,
      `M-400 ${foot + 4}L-120 ${foot - 8} 300 ${foot - 8} 430 ${foot + 4} 320 ${foot + 26} 40 ${foot + 36}-260 ${foot + 24}Z`,
    ),
  );
}
