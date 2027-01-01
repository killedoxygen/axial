import { useCallback, useRef } from 'preact/hooks';
import { leaveBehind } from './motion';

/**
 * A `ref` for a surface that animates out when it unmounts. `leave` is how: a surface leaves in
 * place, a page over the view.
 */
export function useLeave<T extends HTMLElement>(
  leave: (element: T | null) => void = leaveBehind,
): (element: T | null) => void {
  const held = useRef<T | null>(null);
  return useCallback((element: T | null) => {
    if (!element) leave(held.current);
    held.current = element;
  }, []);
}
