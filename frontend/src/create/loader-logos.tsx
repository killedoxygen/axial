import type { JSX } from 'preact';
import type { LoaderKey } from './defaults';

const LOADER_LOGO_SRC: Record<LoaderKey, string> = {
  vanilla: 'vanilla_icon.svg',
  fabric: 'fabric_icon.svg',
  forge: 'forge_icon.svg',
  neoforge: 'neoforge_icon.svg',
  quilt: 'quilt_icon.svg',
};

export function LoaderLogo({ loader, size }: { loader: LoaderKey; size?: number }): JSX.Element {
  return (
    <span
      aria-hidden="true"
      class="cp-loader"
      style={{
        ['--cp-loader-src' as any]: `url("${LOADER_LOGO_SRC[loader]}")`,
        ...(size && { width: `${size}px`, height: `${size}px` }),
      }}
    />
  );
}
