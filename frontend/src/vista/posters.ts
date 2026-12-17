import { hashStr } from '../app/tokens';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { Light } from './lighting';
import { Print, texture } from './print';
import { views } from './views';
import { badlands, desert, savanna } from './drylands';
import { peaks, taiga, cherry } from './highlands';
import { jungle, mushrooms, nether, ocean } from './lowlands';
import { grotto, dripstone, basalt, geode, obsidian } from './caverns';
import { iceSpikes, glacier, saltFlats } from './ice';
import { mangroves, bamboo, cloudForest, reef } from './wetlands';
import { meadow, birch, ancientForest, lavender } from './woodlands';
import { monumentValley, canyon, crimson, warped } from './formations';
import { oasis, fossils, hoodoos, trestle } from './dunes';
import { headland, snowfall, iceberg, fjord } from './north';
import { redwoods, windmill, lilies, temple } from './groves';
import { shelfFungi, cenote, fortress, deepDark } from './depths';
import { chorusFields, kelpForest, volcano, paleGarden } from './wilds';

const vistas = [
  [badlands, desert, savanna, monumentValley, canyon, saltFlats],
  [peaks, taiga, ocean, iceSpikes, glacier, cloudForest],
  [jungle, mangroves, meadow, bamboo, ancientForest, birch],
  [nether, basalt, geode, dripstone, grotto, warped],
  [cherry, crimson, mushrooms, obsidian, reef, lavender],
];
const panoramas = [
  [oasis, fossils, hoodoos, trestle],
  [headland, snowfall, iceberg, fjord],
  [redwoods, windmill, lilies, temple],
  [shelfFungi, cenote, fortress, deepDark],
  [chorusFields, kelpForest, volcano, paleGarden],
];
const landscapes = [...vistas.flat(), ...panoramas.flat()];

type Subject = Pick<EnrichedInstance, 'id' | 'created_at' | 'art_seed'>;

type Poster = { slot: number; seed: number };

/** Assignment follows creation order, independent of which instance is selected or last played. */
export function assign(library: readonly Subject[]): Map<string, Poster> {
  const ordered = [...library].sort(
    (a, b) => Date.parse(a.created_at) - Date.parse(b.created_at) || a.id.localeCompare(b.id),
  );
  const slots = new Map<string, Poster>();
  const deck: number[] = [];
  const remaining = vistas.map((group, i) => ({
    vistas: group.map((scene) => landscapes.indexOf(scene)),
    panoramas: panoramas[i].map((scene) => landscapes.indexOf(scene)),
  }));
  const families = [...remaining.keys()];
  let start = 0;
  for (const instance of ordered) {
    const index = slots.size;
    const seed = hashStr(`${instance.id}:${instance.art_seed}`);
    if (index < landscapes.length) {
      // Shuffle once so even five consecutive creations spanning two rounds
      // see five different families. Rotate the two panoramas each round.
      if (index < families.length) {
        const pick = index + (seed % (families.length - index));
        [families[index], families[pick]] = [families[pick], families[index]];
      }
      const position = index % families.length;
      if (!position) start = index ? (start + 2) % families.length : (seed >>> 16) % families.length;
      const family = families[position];
      const pool = remaining[family];
      const group = (family + start) % remaining.length < 2 ? pool.panoramas : pool.vistas;
      const [slot] = group.splice((seed >>> 8) % group.length, 1);
      deck.push(slot!);
    }
    const edition = Math.floor(index / landscapes.length);
    const slot = deck[index % landscapes.length] + edition * landscapes.length;
    slots.set(instance.id, { slot, seed });
  }
  return slots;
}

export function draw(
  ctx: CanvasRenderingContext2D,
  { seed, slot }: Poster,
  width: number,
  height: number,
  light: Light,
): void {
  const biome = slot % landscapes.length;
  const edition = Math.floor(slot / landscapes.length);
  const view = edition ? views[(biome + edition - 1) % views.length] : undefined;
  const p = new Print(ctx, seed, light, edition ? biome * 3 + edition : 0);
  const scale = Math.min(height / 500, width / 1240) * (view?.zoom ?? 1);
  const reverse = edition % 2 === 1;
  const shift = ((seed >>> 16) / 65536) * 48 - 42;
  const origin = width * (reverse ? 0.67 : 0.72) + (reverse ? -shift : shift) * scale;
  ctx.resetTransform();
  ctx.clearRect(0, 0, width, height);
  ctx.setTransform(reverse ? -scale : scale, 0, 0, scale, origin, (view?.top ?? 0) * scale);
  landscapes[biome](p);
  if (reverse) p.cut('#1b1b31', 'M2980-120H721v123l-67 81-43 4-80 69-49 90-100 38-79 78-74 29-78 147H2980Z');
  view?.draw(p);
  p.finish();
  texture(ctx, width, height);
}
