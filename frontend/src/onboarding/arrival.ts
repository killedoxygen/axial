import { showOnboardingOverlay } from '../app/route';
import { BAR, cadence, STRUM } from '../music/composition';
import { Music } from '../music/music';
import { glideTiming } from '../ui/motion';
import { playCue } from './feedback';
import { playCadence } from './score';

function arrive(frame: HTMLElement | null): void {
  showOnboardingOverlay.value = false;
  // The chord that opens Home gets its bar to itself. The music carries on from there.
  window.setTimeout(() => void Music.play(), BAR * 1000);
  requestAnimationFrame(() => {
    if (document.activeElement === document.body) {
      frame?.querySelector<HTMLElement>('.cp-home .cp-empty .cp-btn')?.focus({ preventScroll: true });
    }
  });
}

export function enterHome(overlay: HTMLElement | null): void {
  playCue('home');
  const frame = document.querySelector<HTMLElement>('.cp-frame');
  if (!overlay?.isConnected || !frame?.animate || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    playCadence(0);
    arrive(frame);
    return;
  }
  overlay.dataset.opening = 'true';
  const exit = overlay.querySelector('.cp-ob-slot');
  const style = exit && getComputedStyle(exit);
  const duration = style ? (parseFloat(style.animationDelay) + parseFloat(style.animationDuration)) * 1000 : 0;
  // The timer's end, and the frame that first shows it.
  playCadence(duration / 1000 + 1 / 60);
  window.setTimeout(() => {
    try {
      const timing = { ...glideTiming('--t-move'), fill: 'backwards' as const };
      const enter = (part: Element | null, note: number, transform: string) =>
        part?.animate([{ transform, opacity: 0 }, {}], { ...timing, delay: note * STRUM * 1000 });
      frame.animate([{ backgroundColor: getComputedStyle(frame).getPropertyValue('--bg') }, {}], timing);
      enter(frame.querySelector('.cp-rail'), 0, 'translateX(-16px)');
      for (const part of frame.querySelectorAll('.cp-topbar > :not(.cp-winctrls)')) enter(part, 1, 'translateY(-12px)');
      const sections = frame.querySelectorAll('.cp-page > :not(.cp-empty), .cp-page > .cp-empty > *');
      sections.forEach((part, i) => enter(part, Math.min(i + 2, cadence.length - 1), 'translateY(12px)'));
    } finally {
      arrive(frame);
    }
  }, duration);
}
