import type { JSX } from 'preact';
import { useId } from 'preact/hooks';
import brandMark from '../../../assets/brand-mark.json';
import type { Tone } from '../generated/Tone';

export type FaceTone = Tone | 'accent';

const head = brandMark.paths.face.split('Z')[0] + 'Z';
const { left_gills: leftGills, right_gills: rightGills } = brandMark.paths;

// Symmetric cutouts keep the eyes and mouth readable against any surface, including artwork.
const expressions: Record<FaceTone | 'hungry', { eyes: string; mouth: string }> = {
  accent: { eyes: 'M165 253v12M335 253v12', mouth: 'M216 290Q250 323 284 290' },
  info: { eyes: 'M165 250v18M335 250v18', mouth: 'M228 300h44' },
  mute: { eyes: 'M140 267q25 18 50 0M310 267q25 18 50 0', mouth: 'M239 311h22' },
  ok: { eyes: 'M131 259q26-45 52 0M317 259q26-45 52 0', mouth: 'M215 294q35 48 70 0' },
  warn: { eyes: 'M160 233v28M340 233v28', mouth: 'M250 300v6' },
  err: { eyes: 'M135 227l46 46m0-46-46 46M319 227l46 46m0-46-46 46', mouth: 'M217 318q33-37 66 0' },
  hungry: { eyes: 'M165 238v12M335 238v12', mouth: 'M250 304v4' },
};
/** What it can look like. */
export type Look = keyof typeof expressions;

export function Face({
  tone = 'accent',
  look = tone,
  size = 28,
}: {
  tone?: FaceTone;
  /** The expression, where it says something else than the colour. */
  look?: Look;
  size?: number;
}): JSX.Element {
  const mask = useId();
  const { eyes, mouth } = expressions[look];
  const small = size < 40;
  const open = look === 'accent' || look === 'info' || look === 'warn' || look === 'hungry';
  const stroke = small ? 28 : 19;
  return (
    <svg
      class="cp-face"
      data-tone={tone}
      width={size}
      height={Math.round(size * 0.68)}
      viewBox="14 70 472 320"
      aria-hidden="true"
    >
      <mask id={mask}>
        <rect width="500" height="500" fill="white" />
        <g fill="none" stroke="black" stroke-linecap="round">
          <path class="cp-face-eyes" d={eyes} stroke-width={open ? stroke + 18 : stroke} />
          <path
            class="cp-face-mouth"
            d={mouth}
            stroke-width={look === 'warn' || look === 'hungry' ? stroke + 16 : stroke - 4}
          />
        </g>
      </mask>
      <g fill="currentColor" mask={`url(#${mask})`}>
        <path d={leftGills} />
        <path d={rightGills} />
        <path d={head} transform={small ? 'translate(-25 -42) scale(1.1 1.14)' : undefined} />
      </g>
    </svg>
  );
}
