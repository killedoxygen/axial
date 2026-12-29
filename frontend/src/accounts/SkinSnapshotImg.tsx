import type { JSX } from 'preact';
import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { getSkinSnapshot, requestSkinSnapshot, subscribeSkinSnapshot, type SkinSnapshotInput } from './skin-snapshot';

/** Drawing takes a while, and a skin is drawn again just when its door may be moving. */
const REDRAW_AFTER_MS = 500;

/** A skin's figure as the app's own render, drawn once and cached. */
export function SkinSnapshotImg({
  cacheKey,
  src,
  variant,
  capeSrc,
  textureIdentity,
  capeIdentity,
  alt,
}: SkinSnapshotInput & { alt: string }): JSX.Element {
  const [, setVersion] = useState(0);
  const input = useMemo<SkinSnapshotInput>(
    () => ({ cacheKey, src, variant, capeSrc, textureIdentity, capeIdentity }),
    [cacheKey, capeIdentity, capeSrc, src, textureIdentity, variant],
  );
  const front = getSkinSnapshot(input);
  // Drawn again, with another cape say, the picture before it stays until the new one is there.
  const last = useRef<string | null>(null);
  if (front.status === 'ready') last.current = front.url;
  if (front.status === 'error') last.current = null;

  useEffect(() => {
    const update = (): void => setVersion((value) => value + 1);
    const unsubscribe = subscribeSkinSnapshot(input, update);
    const timer = window.setTimeout(() => requestSkinSnapshot(input, 4), last.current ? REDRAW_AFTER_MS : 0);
    update();
    return () => {
      window.clearTimeout(timer);
      unsubscribe();
    };
  }, [input]);

  return (
    <span class="cp-figure">
      {last.current ? (
        <img
          src={last.current}
          alt={alt}
          decoding="sync"
          draggable={false}
          // Ahead of the scroll that brings it into sight, which would have to wait for it.
          onLoad={(event) => void event.currentTarget.decode().catch(() => {})}
        />
      ) : (
        <span data-snapshot={front.status === 'error' ? 'error' : 'loading'} role="img" aria-label={alt} />
      )}
    </span>
  );
}
