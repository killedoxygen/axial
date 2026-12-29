import type { JSX } from 'preact';
import { hashStr } from '../app/tokens';
import { accentHue } from '../app/theme';
import type { LoaderKey } from '../create/defaults';
import { loaderLogoSrc } from '../create/loader-logos';
import { resolveTileHue } from './look-guardian';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { InstanceVersionDisplay } from '../generated/InstanceVersionDisplay';

export type VisualInstance = Pick<EnrichedInstance, 'id' | 'name' | 'version_id' | 'art_seed'> & {
  version_display?: Pick<InstanceVersionDisplay, 'loader_key'>;
};

export function artSeedFor(instance: VisualInstance): number {
  const seed = instance.art_seed ?? 0;
  if (seed > 0) return seed >>> 0;
  return hashStr(`${instance.id}:${instance.name}:${instance.version_id}`) || 1;
}

export function nextArtSeed(seed: number): number {
  const next = Math.imul((seed >>> 0) ^ 0x9e3779b9, 2654435761) >>> 0;
  return next || 1;
}

/** The seed's hue, moved off the accent's neighbourhood so a tile never reads as the theme. What stands around the
    tile and draws its marks in the tile's colours asks for it too. */
export function tileHue(inst: VisualInstance): number {
  return resolveTileHue(artSeedFor(inst) % 360, accentHue.value);
}

function isLoaderKey(value: string | undefined): value is LoaderKey {
  return value === 'vanilla' || value === 'fabric' || value === 'quilt' || value === 'forge' || value === 'neoforge';
}

export function InstanceTile({ inst, className }: { inst: VisualInstance; className?: string }): JSX.Element {
  const loader = inst.version_display?.loader_key;
  const logo = loaderLogoSrc(isLoaderKey(loader) ? loader : 'vanilla');
  return (
    <div
      class={className ? `cp-tile ${className}` : 'cp-tile'}
      style={{ '--cp-tile-h': tileHue(inst) }}
      aria-hidden="true"
    >
      <span class="cp-tile-glyph" style={{ '--cp-loader-src': `url("${logo}")` }} />
    </div>
  );
}
