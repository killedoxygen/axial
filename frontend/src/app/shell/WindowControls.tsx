import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { toast, errMessage } from '../toast';
import {
  closeWindow,
  drawsWindowControls,
  isWindowMaximized,
  minimizeWindow,
  ownsWindowFrame,
  toggleWindowMaximized,
} from './window';

const GLYPHS = {
  minimize: 'M0.5 5.5h9',
  maximize: 'M1 1h8v8H1z',
  restore: 'M3 3V1h6v6H7M1 3h6v6H1z',
  close: 'M1 1l8 8M9 1L1 9',
};

function Glyph({ name }: { name: keyof typeof GLYPHS }): JSX.Element {
  return (
    <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" aria-hidden="true">
      <path d={GLYPHS[name]} />
    </svg>
  );
}

/** The launcher draws them on Windows and Linux. */
export function WindowControls(): JSX.Element | null {
  const drawn = drawsWindowControls();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!drawn) return undefined;
    const sync = (): void => {
      void isWindowMaximized()
        .then(setMaximized)
        .catch(() => undefined);
    };
    sync();
    window.addEventListener('resize', sync);
    return () => window.removeEventListener('resize', sync);
  }, [drawn]);

  if (!drawn) return null;
  const report = (error: unknown): void => void toast(errMessage(error), 'err');

  return (
    <div class="cp-winctrls cp-nodrag">
      <button
        type="button"
        class="cp-winctrl"
        data-sound="quiet"
        aria-label="Minimize"
        onClick={() => void minimizeWindow().catch(report)}
      >
        <Glyph name="minimize" />
      </button>
      <button
        type="button"
        class="cp-winctrl"
        data-sound="quiet"
        aria-label={maximized ? 'Restore' : 'Maximize'}
        onClick={() => void toggleWindowMaximized().then(setMaximized).catch(report)}
      >
        <Glyph name={maximized ? 'restore' : 'maximize'} />
      </button>
      <button
        type="button"
        class="cp-winctrl"
        data-sound="quiet"
        data-close="true"
        aria-label="Close"
        onClick={() => void closeWindow().catch((error: unknown) => void toast(errMessage(error), 'warn'))}
      >
        <Glyph name="close" />
      </button>
    </div>
  );
}

/**
 * The strip along the top of a surface that covers the whole frame (the boot splash, onboarding).
 * The window is dragged by it, and it holds the buttons where the launcher draws them.
 */
export function WindowStrip(): JSX.Element | null {
  if (!ownsWindowFrame()) return null;
  return (
    <div class="cp-window-strip cp-drag">
      <WindowControls />
    </div>
  );
}
