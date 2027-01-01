import type { TargetedEvent } from 'preact';
import { useRef } from 'preact/hooks';

/**
 * For a veil with its card inside: a click on the veil itself closes it. A press on the card that is let go beside it,
 * after a drag or selecting text, ends as a click on the veil too, and doesn't count.
 */
export function useVeil(close: () => void) {
  const pressed = useRef(false);
  return {
    onPointerDownCapture: (event: TargetedEvent<HTMLElement>): void => {
      pressed.current = event.target === event.currentTarget;
    },
    onClick: (event: TargetedEvent<HTMLElement>): void => {
      if (pressed.current && event.target === event.currentTarget) close();
    },
  };
}
