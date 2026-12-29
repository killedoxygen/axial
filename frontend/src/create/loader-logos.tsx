import type { JSX } from 'preact';
import type { LoaderKey } from './defaults';

const LOADER_LOGO_SRC: Record<LoaderKey, string> = {
  vanilla: 'vanilla_icon.svg',
  fabric: 'fabric_icon.svg',
  forge: 'forge_icon.svg',
  neoforge: 'neoforge_icon.svg',
  quilt: 'quilt_icon.svg',
};

export function loaderLogoSrc(loader: LoaderKey): string {
  return LOADER_LOGO_SRC[loader];
}

export function LoaderLogo({
  loader,
  size,
  class: className,
}: {
  loader: LoaderKey;
  /** Its side, where its holder does not set it. */
  size?: number;
  class?: string;
}): JSX.Element {
  const src = loaderLogoSrc(loader);
  return (
    <span
      aria-hidden="true"
      class={className ? `cp-loader ${className}` : 'cp-loader'}
      style={{
        ['--cp-loader-src' as any]: `url("${src}")`,
        ...(size && { width: `${size}px`, height: `${size}px` }),
      }}
    />
  );
}
