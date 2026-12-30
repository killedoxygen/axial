import { useEffect } from 'preact/hooks';
import { Sound } from '../app/sound';

/** Something held over the page is about to land here. */
export function useLift(active: boolean): void {
  useEffect(() => {
    if (active) Sound.ui('lift');
  }, [active]);
}
