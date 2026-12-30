import type { JSX } from 'preact';
import type { LoaderKey } from '../create/defaults';
import { LoaderLogo } from '../create/loader-logos';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { InstanceVersionDisplay } from '../generated/InstanceVersionDisplay';

export type VisualInstance = Pick<EnrichedInstance, 'tone'> & {
  version_display?: Pick<InstanceVersionDisplay, 'loader_key'>;
};

/** What `.cp-tone` needs. Whatever draws in an instance's colours beside its tile asks for it too. */
export function toneOf({ tone }: VisualInstance): { 'data-depth': number; 'data-turn': number } {
  const index = tone ?? 0;
  return { 'data-depth': index % 3, 'data-turn': (index * 2) % 7 };
}

/** The loader whose mark stands for an instance. */
export function loaderOf(inst: VisualInstance): LoaderKey {
  const key = inst.version_display?.loader_key;
  return key === 'fabric' || key === 'quilt' || key === 'forge' || key === 'neoforge' ? key : 'vanilla';
}

export function InstanceTile({ inst, className }: { inst: VisualInstance; className?: string }): JSX.Element {
  return (
    <span
      class={className ? `cp-art cp-tile cp-tone ${className}` : 'cp-art cp-tile cp-tone'}
      {...toneOf(inst)}
      aria-hidden="true"
    >
      <LoaderLogo loader={loaderOf(inst)} />
    </span>
  );
}
