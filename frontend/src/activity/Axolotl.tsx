import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { Face } from '../ui/Face';
import { LOOKS, type Ongoing, type OngoingState } from './ongoing';

/** Drawn like the axolotl itself: one colour, round ends, and what is told inside is cut out. */
function Prop({ width, height, d }: { width: number; height: number; d: string }): JSX.Element {
  return (
    <svg class="cp-axo-prop" width={width} height={height} viewBox={`0 0 ${width} ${height}`}>
      <path fill-rule="evenodd" d={d} />
    </svg>
  );
}
const fish = (
  <Prop
    width={13}
    height={8}
    d="M12.8 4C11.6 1.7 9.9.8 8 .8 6.5.8 5.2 1.5 4.1 2.7L2.5.9A1.15 1.15 0 0 0 .5 2C.9 2.7 1.1 3.3 1.1 4S.9 5.3.5 6A1.15 1.15 0 0 0 2.5 7.1L4.1 5.3C5.2 6.5 6.5 7.2 8 7.2 9.9 7.2 11.6 6.3 12.8 4ZM9.3 2.5A.9.9 0 1 1 9.3 4.3.9.9 0 0 1 9.3 2.5Z"
  />
);
/** What an act needs beside the axolotl. */
const PROPS: Partial<Record<OngoingState, JSX.Element>> = {
  fetching: (
    <>
      {fish}
      {fish}
    </>
  ),
  carrying: (
    <Prop
      width={12}
      height={9}
      d="M3 0H9A3 3 0 0 1 12 3V3.3H0V3A3 3 0 0 1 3 0ZM0 4.6H4.5V5.1A1.5 1.5 0 0 0 7.5 5.1V4.6H12V6.5A2.5 2.5 0 0 1 9.5 9H2.5A2.5 2.5 0 0 1 0 6.5Z"
    />
  ),
  ahead: (
    <span class="cp-axo-wind">
      <span />
      <span />
      <span />
    </span>
  ),
};

/** Once it has come into its state. */
const COMES_FOR_MS = 1200;
/** Between two rounds: short where the water moves anyway, long for what may stand there for hours. */
const restOf = ({ state, progress }: Ongoing): number => {
  if (progress !== undefined) return 700;
  return state === 'ahead' || state === 'crashed' || state === 'failed' || state === 'alarming' ? 8000 : 3000;
};

/**
 * The axolotl that lives in the top bar, playing what goes on: once how it came to it, then its act, round after
 * round. In between nothing runs at all, because the smallest thing that moves keeps the whole window being drawn.
 * The acts are in `axolotl.css`. Give it a key for each state.
 */
export function Axolotl({
  item,
  isAwake,
  hasFriend,
}: {
  item: Ongoing;
  isAwake: boolean;
  hasFriend: boolean;
}): JSX.Element {
  const { state, tone } = item;
  const [round, setRound] = useState(0);
  const [rests, setRests] = useState(true);
  useEffect(() => {
    if (!rests) return undefined;
    const next = (): void => {
      setRound(round + 1);
      setRests(false);
    };
    const timer = window.setTimeout(next, round === 0 ? COMES_FOR_MS : restOf(item));
    return () => window.clearTimeout(timer);
  }, [rests]);
  const face = <Face tone={tone} look={isAwake ? 'accent' : LOOKS[state]} size={26} />;
  return (
    <span class="cp-axo" data-act={state} data-round={round % 3} data-rests={rests} aria-hidden="true">
      {hasFriend && <span class="cp-axo-body cp-axo-friend">{face}</span>}
      <span
        class="cp-axo-body"
        onAnimationEnd={({ target, currentTarget }) => {
          if (target !== currentTarget) setRests(true);
        }}
      >
        {face}
      </span>
      {PROPS[state]}
    </span>
  );
}
