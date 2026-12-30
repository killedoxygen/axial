import type { ComponentChildren, JSX } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';
import { reduced } from '../ui/motion';
import { playNotch } from './feedback';

/** Typing goes on naming one choice while the keys come this close together. */
const TYPING = 900;
/** How fast the dial closes in on the choice it turns to. */
const GLIDE = 38;
/** A push this soon after the last one goes on from where that one was going. */
const PUSH = 200;
/** While it is pushed the dial leans to the next choice. Let go for this long, it rests on the nearest. */
const LET_GO = 80;

/** Every choice on a dial over the picture: the one in the middle is the one chosen. Scroll it, step it or type. */
export function Dial<T extends string>({
  label,
  values,
  value,
  find,
  onChange,
  onClose,
  children,
}: {
  label: string;
  values: readonly T[];
  value: T;
  /** The choice typed text names. */
  find: (text: string) => T | undefined;
  onChange: (value: T) => void;
  onClose: () => void;
  children: (value: T) => ComponentChildren;
}): JSX.Element {
  const dial = useRef<HTMLUListElement>(null);
  const typed = useRef({ text: '', at: 0 });
  const at = values.indexOf(value);
  const turning = useRef({ to: 0, at: -PUSH, frame: 0 });
  /** Where the dial is going, or the choice it rests on. */
  const heading = (): number => (performance.now() - turning.current.at < PUSH ? turning.current.to : at);
  /** Turns to the nearest choice at once. A browser's own snapping waits for the wheel to stop, then drifts there. */
  const turnTo = (to: number, glides = !reduced()): void => {
    const list = dial.current;
    if (!list) return;
    const { current: turn } = turning;
    const row = list.querySelector('li')!.offsetHeight;
    turn.to = Math.max(0, Math.min(values.length - 1, to));
    turn.at = performance.now();
    if (!glides) {
      list.scrollTop = Math.round(turn.to) * row;
      return;
    }
    if (turn.frame) return;
    list.style.scrollSnapType = 'none';
    let top = list.scrollTop;
    let then = turn.at;
    const step = (now: number): void => {
      const nearest = Math.round(turn.to);
      const pushed = now - turn.at < LET_GO;
      const end = (pushed ? (nearest + turn.to) / 2 : nearest) * row;
      top += (end - top) * (1 - Math.exp(Math.min(0, then - now) / GLIDE));
      then = now;
      const there = !pushed && Math.abs(end - top) < 0.5;
      list.scrollTop = there ? end : top;
      turn.frame = there ? 0 : requestAnimationFrame(step);
      if (there) list.style.scrollSnapType = '';
    };
    turn.frame = requestAnimationFrame(step);
  };
  useLayoutEffect(() => {
    turnTo(at, false);
    dial.current?.focus({ preventScroll: true });
  }, []);

  const onKeyDown = (event: KeyboardEvent): void => {
    const text = event.timeStamp - typed.current.at < TYPING ? typed.current.text : '';
    if (event.key === 'ArrowDown') turnTo(Math.round(heading()) + 1);
    else if (event.key === 'ArrowUp') turnTo(Math.round(heading()) - 1);
    else if (event.key === 'Home') turnTo(0, false);
    else if (event.key === 'End') turnTo(values.length - 1, false);
    else if (event.key === 'Enter' || event.key === 'Escape' || (event.key === ' ' && !text)) onClose();
    else if (/^[\w. ]$/.test(event.key) && !event.metaKey && !event.ctrlKey) {
      typed.current = { text: text + event.key, at: event.timeStamp };
      const match = find(typed.current.text.trim().toLowerCase());
      if (match) turnTo(values.indexOf(match), false);
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };

  return (
    <div class="cp-ob-dial">
      <ul
        ref={dial}
        role="listbox"
        aria-label={label}
        aria-activedescendant="cp-ob-dial-at"
        tabIndex={0}
        onKeyDown={onKeyDown}
        onClick={({ target, currentTarget }) => {
          const rows = [...currentTarget.querySelectorAll('li')];
          const row = rows.findIndex((item) => target instanceof Node && item.contains(target));
          // As many rows show below the middle as fit above it. The rest are under the words at the foot.
          const shown = parseFloat(getComputedStyle(currentTarget).paddingTop) / rows[0].offsetHeight;
          if (row < 0 || row === at || Math.abs(row - at) > shown) onClose();
          else turnTo(row);
        }}
        onWheel={(event) => {
          event.preventDefault();
          turnTo(heading() + event.deltaY / event.currentTarget.querySelector('li')!.offsetHeight);
        }}
        onScroll={({ currentTarget }) => {
          const row = currentTarget.querySelector('li')?.offsetHeight;
          const next = row && values[Math.round(currentTarget.scrollTop / row)];
          if (!next || next === value) return;
          playNotch();
          onChange(next);
        }}
      >
        {values.map((item) => (
          <li key={item} id={item === value ? 'cp-ob-dial-at' : undefined} role="option" aria-selected={item === value}>
            {children(item)}
          </li>
        ))}
      </ul>
    </div>
  );
}
