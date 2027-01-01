import { signal } from '@preact/signals';
import { useEffect, useState } from 'preact/hooks';
import { desktopChromeMode, desktopPlatform, isRecord, loadDesktopChrome, nativeCommands } from '../../platform/native';

/**
 * The window's chrome. The desktop shell says which it is:
 * - `mac-overlay`: the system's traffic lights float over the top of the rail.
 * - `custom-frameless` (Windows, Linux): no system frame, so `WindowControls` draws the buttons.
 * - `native-decorated` and `browser`: the system frames the window and nothing is drawn here.
 * `html[data-desktop-chrome]` and `html[data-desktop-platform]` carry this to `chrome.css`, and
 * `html[data-window-round]` is there while the page has to round the window's corners (Linux).
 */

export const windowMaximized = signal(false);

/** Whether the player is busy with another window. */
export function useWindowCalm(): boolean {
  const [calm, setCalm] = useState(false);
  useEffect(() => {
    const update = (): void => {
      setCalm(document.hidden || !document.hasFocus());
    };
    update();
    window.addEventListener('focus', update);
    window.addEventListener('blur', update);
    document.addEventListener('visibilitychange', update);
    return () => {
      window.removeEventListener('focus', update);
      window.removeEventListener('blur', update);
      document.removeEventListener('visibilitychange', update);
    };
  }, []);
  return calm;
}

export function drawsWindowControls(): boolean {
  return desktopChromeMode() === 'custom-frameless';
}

/** Whether the launcher, not a system title bar, is what the window is dragged by. */
export function ownsWindowFrame(): boolean {
  return drawsWindowControls() || desktopChromeMode() === 'mac-overlay';
}

async function command(name: string): Promise<unknown> {
  return nativeCommands()?.invoke(name);
}

export async function minimizeWindow(): Promise<void> {
  await command('window_minimize');
}

export async function closeWindow(): Promise<void> {
  await command('window_close');
}

export async function toggleWindowMaximized(): Promise<void> {
  await command('window_toggle_maximize');
}

async function readWindowShape(): Promise<void> {
  const shape = await command('window_shape').catch(() => null);
  if (!isRecord(shape)) return;
  windowMaximized.value = shape.maximized === true;
  document.documentElement.toggleAttribute('data-window-round', shape.round === true);
}

// WKWebView and WebKitGTK ignore CSS app-region, so a listener moves the window. `.cp-drag` drags
// across its whole area, controls excepted; the rail and an overlay's backdrop
// (`[data-window-drag-strip]`) drag only within the chrome's height.
const NOT_A_HANDLE = '.cp-nodrag, button, input, select, textarea, a, [role="button"]';

function chromeHeight(): number {
  return parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--chrome-h')) || 0;
}

function dragsWindow(event: MouseEvent): boolean {
  const target = event.target;
  if (event.button !== 0 || !(target instanceof Element) || target.closest(NOT_A_HANDLE)) return false;
  if (target.closest('.cp-drag')) return true;
  return target.matches('[data-window-drag-strip]') && event.clientY < chromeHeight();
}

function installWindowDrag(): void {
  document.addEventListener('mousedown', (event) => {
    if (!dragsWindow(event)) return;
    event.preventDefault();
    void command(event.detail === 2 ? 'window_toggle_maximize' : 'window_start_dragging');
  });
  // A press on a backdrop's strip moves the window; it must not also dismiss the overlay.
  document.addEventListener(
    'click',
    (event) => {
      if (event.target instanceof Element && event.target.matches('[data-window-drag-strip]') && dragsWindow(event)) {
        event.stopPropagation();
      }
    },
    true,
  );
}

export async function installWindowChrome(): Promise<void> {
  await loadDesktopChrome();
  const root = document.documentElement;
  root.dataset.desktopPlatform = desktopPlatform();
  root.dataset.desktopChrome = desktopChromeMode();
  if (ownsWindowFrame()) installWindowDrag();
  if (!drawsWindowControls()) return;
  window.addEventListener('resize', () => void readWindowShape());
  await readWindowShape();
}
