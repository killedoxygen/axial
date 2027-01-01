import type { RefObject } from 'preact';
import { useLayoutEffect } from 'preact/hooks';

/** Says on a scrolling list which of its edges has more behind it, for `.cp-fades`. `deps` are what its length follows. */
export function useScrollEdges(ref: RefObject<HTMLElement | null>, deps: unknown[]): void {
  useLayoutEffect(() => {
    const list = ref.current;
    if (!list) return undefined;
    const mark = (): void => {
      list.toggleAttribute('data-more-above', list.scrollTop > 4);
      list.toggleAttribute('data-more-below', list.scrollHeight - list.scrollTop - list.clientHeight > 4);
    };
    mark();
    list.addEventListener('scroll', mark, { passive: true });
    const observer = new ResizeObserver(mark);
    observer.observe(list);
    return () => {
      list.removeEventListener('scroll', mark);
      observer.disconnect();
    };
  }, deps);
}
