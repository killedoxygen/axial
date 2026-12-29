import type { ComponentChildren, JSX } from 'preact';
import { useState } from 'preact/hooks';
import { Icon, type IconName } from './Icons';

function show(image: HTMLImageElement): void {
  if (image.naturalWidth <= 64) image.dataset.pixel = 'true';
  image.dataset.loaded = 'true';
}

/** A picture filling its holder. It fades in once it is there; small pixel art stays crisp. */
export function Picture({ url, onFail }: { url: string; onFail?: () => void }): JSX.Element {
  return (
    <img
      class="cp-picture"
      src={url}
      alt=""
      loading="lazy"
      decoding="async"
      draggable={false}
      ref={(image) => {
        // A picture the browser already holds is there from the first frame, not faded in again.
        if (image?.complete && image.naturalWidth > 0) show(image);
      }}
      onLoad={(event) => show(event.currentTarget)}
      onError={onFail}
    />
  );
}

/**
 * What a thing looks like, in a square holder: its own picture, or what stands for it when it has none or it fails
 * to load.
 */
export function Art({
  url,
  icon,
  size,
  children,
}: {
  url?: string;
  icon?: IconName;
  /** Its side, where no row sets it. */
  size?: number;
  /** What stands for it instead of an icon. */
  children?: ComponentChildren;
}): JSX.Element {
  const [failed, setFailed] = useState<string | null>(null);
  return (
    <span class="cp-art" style={size ? { '--pic': `${size}px` } : undefined} aria-hidden="true">
      {url && failed !== url ? (
        <Picture url={url} onFail={() => setFailed(url)} />
      ) : (
        (children ?? (icon && <Icon name={icon} size={16} />))
      )}
    </span>
  );
}
