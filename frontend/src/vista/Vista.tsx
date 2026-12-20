import { computed, signal } from '@preact/signals';
import type { JSX } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';
import { onGameplayIdle, presentationPaused } from '../ui/use-now';
import { useTheme } from '../app/use-theme';
import { instances } from '../instances/state';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

const posters = signal<typeof import('./posters')>();
const slots = computed(() => posters.value?.assign(instances.value));

export async function warmVistas(): Promise<void> {
  try {
    posters.value ??= await import('./posters');
  } catch {
    // A missing illustration must never hold up the launcher.
  }
}

export function Vista({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const ref = useRef<HTMLCanvasElement>(null);
  const renderer = posters.value;
  const { hue, vibrancy } = useTheme();
  const { slot, seed } = slots.value?.get(inst.id) ?? {};

  useLayoutEffect(() => {
    if (!renderer) {
      void warmVistas();
      return;
    }
    const canvas = ref.current;
    const ctx = canvas?.getContext('2d', { willReadFrequently: true });
    if (!canvas || !ctx || slot === undefined || seed === undefined) return;
    let drawn = false;
    const paint = (): void => {
      if (presentationPaused()) {
        if (document.hidden && drawn) {
          canvas.width = canvas.height = 0;
          drawn = false;
        }
        return;
      }
      const { width, height } = canvas.getBoundingClientRect();
      if (width <= 0 || height <= 0) return;
      const ratio = Math.min(window.devicePixelRatio || 1, 4096 / width, Math.sqrt(7_000_000 / (width * height)));
      const w = Math.round(width * ratio);
      const h = Math.round(height * ratio);
      if (drawn && canvas.width === w && canvas.height === h) return;
      canvas.width = w;
      canvas.height = h;
      renderer.draw(ctx, { seed, slot }, w, h, { hue, vibrancy });
      drawn = true;
    };
    paint();
    const observer = new ResizeObserver(paint);
    observer.observe(canvas);
    const unsubscribe = onGameplayIdle(paint);
    document.addEventListener('visibilitychange', paint);
    return () => {
      unsubscribe();
      document.removeEventListener('visibilitychange', paint);
      observer.disconnect();
    };
  }, [seed, slot, renderer, hue, vibrancy]);

  return <canvas ref={ref} class="cp-vista" aria-hidden="true" />;
}
