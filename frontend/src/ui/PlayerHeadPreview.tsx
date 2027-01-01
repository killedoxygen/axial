import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { DEFAULT_SKINS } from '../accounts/default-skins';

export function PlayerHeadPreview({
  textureSrc,
  size = 48,
  radius = 8,
}: {
  textureSrc?: string;
  size?: number | string;
  radius?: number;
}): JSX.Element {
  const [failedTextureSrcs, setFailedTextureSrcs] = useState<Set<string>>(() => new Set());
  const fallbackSrc = DEFAULT_SKINS[0].src;
  const dim = typeof size === 'number' ? `${size}px` : size;
  const skinTextureSrc = textureSrc && !failedTextureSrcs.has(textureSrc) ? textureSrc : fallbackSrc;

  const markTextureFailed = (failedSrc: string): void => {
    if (failedSrc === fallbackSrc) return;
    setFailedTextureSrcs((current) => {
      if (current.has(failedSrc)) return current;
      const next = new Set(current);
      next.add(failedSrc);
      return next;
    });
  };

  return (
    <div class="cp-player-head" aria-hidden="true" style={{ width: dim, height: dim, borderRadius: `${radius}px` }}>
      <div class="cp-player-head-texture">
        <div class="cp-player-head-texture-layer cp-player-head-texture-face">
          <img src={skinTextureSrc} alt="" draggable={false} onError={() => markTextureFailed(skinTextureSrc)} />
        </div>
        <div class="cp-player-head-texture-layer cp-player-head-texture-hat">
          <img src={skinTextureSrc} alt="" draggable={false} onError={() => markTextureFailed(skinTextureSrc)} />
        </div>
      </div>
    </div>
  );
}
