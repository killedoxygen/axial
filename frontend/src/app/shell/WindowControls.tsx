import type { JSX } from 'preact';
import { toast, errMessage } from '../toast';
import {
  closeWindow,
  drawsWindowControls,
  minimizeWindow,
  ownsWindowFrame,
  toggleWindowMaximized,
  useWindowCalm,
  windowMaximized,
} from './window';

const GLYPHS = {
  minimize: 'M1 5h8',
  maximize: 'M2.5 1h5A1.5 1.5 0 0 1 9 2.5v5A1.5 1.5 0 0 1 7.5 9h-5A1.5 1.5 0 0 1 1 7.5v-5A1.5 1.5 0 0 1 2.5 1z',
  restore:
    'M2.1 3.4h3.2a1.3 1.3 0 0 1 1.3 1.3v3.2a1.3 1.3 0 0 1-1.3 1.3H2.1A1.3 1.3 0 0 1 .8 7.9V4.7a1.3 1.3 0 0 1 1.3-1.3zM3.6.8h3.8a1.8 1.8 0 0 1 1.8 1.8v3.8',
  close: 'M1.2 1.2l7.6 7.6M8.8 1.2L1.2 8.8',
};

function Control({
  glyph,
  label,
  act,
}: {
  glyph: keyof typeof GLYPHS;
  label: string;
  act: () => Promise<void>;
}): JSX.Element {
  return (
    <button
      type="button"
      class="cp-winctrl"
      data-sound="quiet"
      data-close={glyph === 'close' || undefined}
      aria-label={label}
      onClick={() => void act().catch((error: unknown) => void toast(errMessage(error), 'warn'))}
    >
      <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
        <path d={GLYPHS[glyph]} />
      </svg>
    </button>
  );
}

/** The launcher draws them on Windows and Linux, above everything else. */
export function WindowControls(): JSX.Element | null {
  const calm = useWindowCalm();
  if (!drawsWindowControls()) return null;
  const maximized = windowMaximized.value;
  return (
    <div class="cp-winctrls cp-nodrag" data-calm={calm}>
      <Control glyph="minimize" label="Minimize" act={minimizeWindow} />
      <Control
        glyph={maximized ? 'restore' : 'maximize'}
        label={maximized ? 'Restore' : 'Maximize'}
        act={toggleWindowMaximized}
      />
      <Control glyph="close" label="Close" act={closeWindow} />
    </div>
  );
}

/** What a surface over the whole frame is dragged by. */
export function WindowStrip(): JSX.Element | null {
  return ownsWindowFrame() ? <div class="cp-window-strip cp-drag" /> : null;
}
