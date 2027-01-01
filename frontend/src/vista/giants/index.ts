import type { PlaceName } from '../places';
import type { Coat, Giant } from '../scene';
import { bear } from './bear';
import { camel } from './camel';
import { deer } from './deer';
import { fox } from './fox';
import { hedgehog } from './hedgehog';
import { owl } from './owl';
import { ram } from './ram';
import { rhino } from './rhino';
import { snail } from './snail';
import { toad } from './toad';
import { turtle } from './turtle';
import { whale } from './whale';

const giants = {
  turtle,
  fox,
  whale,
  bear,
  owl,
  deer,
  snail,
  toad,
  ram,
  hedgehog,
  rhino,
  camel,
} satisfies Record<string, Giant>;

/** Every giant in every place it can live in. */
export const homes = (Object.entries(giants) as [keyof typeof giants, Giant][]).flatMap(([name, giant]) =>
  (Object.entries(giant.homes) as [PlaceName, Coat][]).map(([place, coat]) => ({ name, giant, place, coat })),
);
