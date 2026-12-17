import { useEffect } from 'preact/hooks';
import { showOnboardingOverlay } from './route';
import { bootstrapState } from './store';
import { SHORTCUTS, shortcutMatches } from './shortcuts';

export function useShortcuts(): void {
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent): void => {
      if (e.defaultPrevented || bootstrapState.value !== 'ready' || showOnboardingOverlay.value) return;
      if (document.querySelector('[aria-modal="true"]:not([inert])')) return;
      const target = e.target as HTMLElement | null;
      if (target?.closest('input, textarea, [contenteditable]')) return;
      for (const def of SHORTCUTS) {
        if (!shortcutMatches(def, e)) continue;
        if (def.preventsDefault !== false) e.preventDefault();
        def.run();
        return;
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);
}
