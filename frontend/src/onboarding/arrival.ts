import { showOnboardingOverlay } from '../app/route';
import { Music } from '../music/music';
import { glideTiming } from '../ui/motion';
import { playCue } from './feedback';

/** Place the real Home name where the player typed it. The greeting fills in as the frame settles. */
function greet(source: HTMLElement, title: HTMLElement, timing: KeyframeAnimationOptions): void {
  const name = title.lastElementChild;
  const welcome = title.firstElementChild;
  if (!name || !welcome) return;
  title.style.animation = 'none';
  const start = source.getBoundingClientRect();
  const end = name.getBoundingClientRect();
  const bounds = title.getBoundingClientRect();
  title.style.transformOrigin = `${end.left - bounds.left + end.width / 2}px ${end.top - bounds.top + end.height / 2}px`;
  const x = start.left + start.width / 2 - end.left - end.width / 2;
  const y = start.top + start.height / 2 - end.top - end.height / 2;
  const scale = parseFloat(getComputedStyle(source).fontSize) / parseFloat(getComputedStyle(name).fontSize);
  title.animate([{ transform: `translate(${x}px, ${y}px) scale(${scale})` }, {}], timing);
  welcome.animate([{ opacity: 0 }, {}], { ...timing, delay: 145 });
}

function arrive(frame: HTMLElement | null): void {
  showOnboardingOverlay.value = false;
  void Music.play();
  requestAnimationFrame(() => {
    if (document.activeElement === document.body) {
      frame?.querySelector<HTMLElement>('.cp-home--empty > .cp-btn')?.focus({ preventScroll: true });
    }
  });
}

export function enterHome(overlay: HTMLElement | null): void {
  playCue('home');
  const frame = document.querySelector<HTMLElement>('.cp-frame');
  if (!overlay?.isConnected || !frame?.animate || matchMedia('(prefers-reduced-motion: reduce)').matches) {
    arrive(frame);
    return;
  }
  const source = overlay.querySelector<HTMLElement>('.cp-ob-name');
  const title = frame.querySelector<HTMLElement>('.cp-home-welcome');
  const shared = source && title && source.textContent === title.lastElementChild?.textContent;
  overlay.dataset.opening = shared ? 'greet' : 'fade';
  const exit = overlay.querySelector('.cp-ob-slot');
  const style = exit && getComputedStyle(exit);
  const duration = style ? (parseFloat(style.animationDelay) + parseFloat(style.animationDuration)) * 1000 : 0;
  window.setTimeout(() => {
    try {
      const size = glideTiming('--t-size');
      const timing = { ...size, duration: size.duration * 1.5, fill: 'backwards' as const };
      if (shared) greet(source, title, timing);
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
