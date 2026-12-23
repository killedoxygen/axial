import type { JSX } from 'preact';
import { useLayoutEffect, useState } from 'preact/hooks';
import { PlayerHeadPreview } from '../ui/PlayerHeadPreview';
import { readPortrait, type Pixel } from './portrait';
import type { Identity } from './use-identity';

export function Face({ identity }: { identity: Identity }): JSX.Element {
  const { player, match } = identity;
  const src = player.src;
  const matched = match?.src === src ? match.pixels : null;
  const [pixels, setPixels] = useState<Pixel[] | null>();
  useLayoutEffect(() => {
    if (matched) {
      setPixels(matched);
      return;
    }
    let current = true;
    void readPortrait(src).then(
      (next) => {
        if (current) setPixels(next);
      },
      () => {
        if (current) setPixels(null);
      },
    );
    return () => {
      current = false;
    };
  }, [src, matched]);

  return (
    <div class="cp-ob-pixels" aria-hidden="true">
      {pixels === null ? (
        <PlayerHeadPreview textureSrc={src} size="100%" radius={0} />
      ) : (
        pixels?.map((pixel, i) => {
          const x = i % 8;
          const y = Math.floor(i / 8);
          const distance = Math.hypot(Math.min(Math.abs(x - 2), Math.abs(x - 5)), y - 4);
          return (
            <span
              key={i}
              style={{
                '--wave': x + y,
                '--distance': distance,
                '--tone': pixel.tone,
                backgroundColor: pixel.color,
              }}
            />
          );
        })
      )}
    </div>
  );
}
