import { hashStr } from '../app/tokens';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { homes } from './giants';
import { distance, drifts, floor, type Place, places } from './places';
import { Print, texture } from './print';
import { mirror, settle, shore } from './scene';

type Subject = Pick<EnrichedInstance, 'id' | 'created_at' | 'art_seed'>;
type Poster = { slot: number; seed: number };

/**
 * Every instance has its own order of favourites and takes the first that nobody older has: a new giant while there
 * are some, then a giant in a new place. So when one is deleted, the others keep their pictures, save for the few that
 * had wanted the same.
 */
export function assign(library: readonly Subject[]): Map<string, Poster> {
  const ordered = [...library].sort(
    (a, b) => Date.parse(a.created_at) - Date.parse(b.created_at) || a.id.localeCompare(b.id),
  );
  const posters = new Map<string, Poster>();
  const taken = homes.map(() => 0);
  for (const { id, art_seed } of ordered) {
    const seed = hashStr(`${id}:${art_seed}`);
    const rivals = (slot: number): number =>
      taken[slot] * 1000 + taken.reduce((sum, count, i) => sum + (homes[i].name === homes[slot].name ? count : 0), 0);
    const [slot] = homes
      .map((_, slot) => ({ slot, rivals: rivals(slot), order: hashStr(`${slot}:${seed}`) }))
      .sort((a, b) => a.rivals - b.rivals || a.order - b.order)
      .map((choice) => choice.slot);
    taken[slot]++;
    posters.set(id, { slot, seed });
  }
  return posters;
}

export function draw(
  ctx: CanvasRenderingContext2D,
  { seed, slot }: Poster,
  width: number,
  height: number,
  hue?: number,
): void {
  const { giant, coat, place: name } = homes[slot];
  const place: Place = places[name];
  const p = new Print(ctx, seed, hue);
  const pick = <T>(list: readonly T[]): T => list[Math.floor(p.range(0, list.length))];
  const scale = Math.min(height / 500, width / 1240);
  const origin = width * 0.72 + p.range(-30, -4) * scale;
  const turned = p.range(0, 1) < 0.5;
  const fluid = place.floor === 'water' || place.floor === 'lava';
  const wet =
    fluid && giant.ground !== 'dry' && (giant.ground === 'water' || place.floor === 'lava' || p.range(0, 1) < 0.65);
  const sky = pick(place.skies);
  const size = p.range(70, 90);
  const sun = pick(giant.suns);
  const around = (): void => ctx.setTransform(scale, 0, 0, scale, origin, 0);
  const facing = (): void => (turned ? ctx.setTransform(-scale, 0, 0, scale, origin - 30 * scale, 0) : around());

  ctx.resetTransform();
  ctx.clearRect(0, 0, width, height);
  facing();
  giant.body(p, coat, place);
  const reach = size / 2 + 12;
  const open = place.far !== 'cavern';
  settle(p, giant, place, open ? [sun[0] - reach, sun[1] - reach, sun[0] + reach, sun[1] + reach] : [0, 0, 0, 0]);
  giant.front?.(p, coat, place);

  if (wet) {
    mirror(p, giant.foot, place.floor === 'water' ? 0.5 : 0.4);
    giant.over?.(p, coat);
    p.cut(place.foam, giant.waves);
  } else {
    drifts(p, place, giant.foot);
  }
  around();
  shore(p, place);
  facing();
  p.behind(() => {
    for (let i = 0; place.air && i < 46; i++) {
      const [x, y] = [p.range(-520, 380), p.range(50, 430)];
      if (Math.abs(x - sun[0]) > reach || Math.abs(y - sun[1]) > reach)
        p.block(pick(place.air), x, y, p.range(2.5, 6), 3);
    }
    floor(p, place, sky, sun[0], wet);
    distance(p, place);
    const [top, horizon] = [p.tint(sky[0], 'dusk', 0.45), p.tint(sky[1], 'afterglow', 0.45)];
    if (open) p.sky([top, horizon], p.tint(place.cloud, 'cloud', 0.5), '#fff2c8', sun, size);
    else p.block(p.wash(0, 340, top, horizon), -2600, 0, 5200, 750);
  });
  texture(ctx, width, height);
}
