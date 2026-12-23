import type { ComponentChildren, JSX } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';
import { reduced } from '../ui/motion';
import { playNotch } from './feedback';

/** Typing goes on naming one choice while the keys come this close together. */
const TYPING = 900;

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
  const turnTo = (index: number, behavior: ScrollBehavior): void => {
    const row = dial.current?.querySelectorAll('li')[Math.max(0, Math.min(values.length - 1, index))];
    row?.scrollIntoView({ block: 'center', behavior: reduced() ? 'instant' : behavior });
  };
  useLayoutEffect(() => {
    turnTo(at, 'instant');
    dial.current?.focus({ preventScroll: true });
  }, []);

  const onKeyDown = (event: KeyboardEvent): void => {
    const text = event.timeStamp - typed.current.at < TYPING ? typed.current.text : '';
    if (event.key === 'ArrowDown') turnTo(at + 1, 'smooth');
    else if (event.key === 'ArrowUp') turnTo(at - 1, 'smooth');
    else if (event.key === 'Home') turnTo(0, 'instant');
    else if (event.key === 'End') turnTo(values.length - 1, 'instant');
    else if (event.key === 'Enter' || event.key === 'Escape' || (event.key === ' ' && !text)) onClose();
    else if (/^[\w. ]$/.test(event.key) && !event.metaKey && !event.ctrlKey) {
      typed.current = { text: text + event.key, at: event.timeStamp };
      const match = find(typed.current.text.trim().toLowerCase());
      if (match) turnTo(values.indexOf(match), 'instant');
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
          else turnTo(row, 'smooth');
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
