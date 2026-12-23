import { showOnboardingOverlay } from '../app/route';
import { BAR } from '../music/composition';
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
      frame?.querySelector<HTMLElement>('.cp-home--empty > .cp-btn')?.focus({ preventScroll: true });
    }
  });
}

export function enterHome(overlay: HTMLElement | null): void {
  playCue('home');
  playCadence();
  const frame = document.querySelector<HTMLElement>('.cp-frame');
  if (!overlay?.isConnected || !frame?.animate || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    arrive(frame);
    return;
  }
  overlay.dataset.opening = 'true';
  const exit = overlay.querySelector('.cp-ob-slot');
  const style = exit && getComputedStyle(exit);
  const duration = style ? (parseFloat(style.animationDelay) + parseFloat(style.animationDuration)) * 1000 : 0;
  window.setTimeout(() => {
    try {
      const size = glideTiming('--t-size');
      const timing = { ...size, duration: size.duration * 1.5, fill: 'backwards' as const };
      frame.animate([{ backgroundColor: getComputedStyle(frame).getPropertyValue('--bg') }, {}], timing);
      frame.querySelector('.cp-rail')?.animate([{ transform: 'translateX(-16px)', opacity: 0 }, {}], timing);
      for (const part of frame.querySelectorAll('.cp-topbar > :not(.cp-winctrls)')) {
        part.animate([{ transform: 'translateY(-12px)', opacity: 0 }, {}], { ...timing, delay: 55 });
      }
    } finally {
      arrive(frame);
    }
  }, duration);
}
