import type { CSSProperties, TargetedPointerEvent } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { local, saveLocalState } from '../app/local-state';
import { Sound } from '../app/sound';

/** How far an overlay stays from the edge of the window, as its CSS has it. */
const MARGIN = 16;
const DRAG_IGNORE_SELECTOR = 'input, textarea, select, button, a, [data-drag-ignore="true"]';

/** How much of the free room is left of an overlay and above it, each from 0 to 1. */
interface Shares {
  x: number;
  y: number;
}

function storedShares(id: string): Shares | null {
  const { scaleX: x, scaleY: y } = local.overlayPositions[id] ?? {};
  return Number.isFinite(x) && Number.isFinite(y) ? { x: x!, y: y! } : null;
}

const styleOf = ({ x, y }: Shares) => ({ '--share-x': String(x), '--share-y': String(y) });

/**
 * An overlay that is dragged by a part of it and stays where it was put. Only its shares of the free room are known
 * here; the CSS makes a place of them, so it keeps to the window whatever size either of them has.
 */
export function useDraggableOverlay<T extends HTMLElement>(id: string) {
  const surfaceRef = useRef<T>(null);
  const endDrag = useRef<(() => void) | null>(null);
  const [shares, setShares] = useState(() => storedShares(id));
  useEffect(() => () => endDrag.current?.(), []);

  const onPointerDown = (event: TargetedPointerEvent<HTMLElement>): void => {
    const surface = surfaceRef.current;
    if (event.button !== 0 || !surface || (event.target as Element).closest(DRAG_IGNORE_SELECTOR)) return;
    event.preventDefault();
    endDrag.current?.();

    const { clientX, clientY } = event;
    const { left, top, width, height } = surface.getBoundingClientRect();
    const roomX = window.innerWidth - width - 2 * MARGIN;
    const roomY = window.innerHeight - height - 2 * MARGIN;
    const share = (used: number, room: number): number => (room > 0 ? Math.min(Math.max(used / room, 0), 1) : 0.5);
    const sharesAt = (x: number, y: number): Shares => ({
      x: share(left - MARGIN + x - clientX, roomX),
      y: share(top - MARGIN + y - clientY, roomY),
    });
    let at = sharesAt(clientX, clientY);
    let moved = false;
    setShares(at);

    // Straight to the element: drawing what is in it for every move would be too slow.
    const move = (moveEvent: PointerEvent): void => {
      if (!moved) Sound.ui('lift');
      moved = true;
      at = sharesAt(moveEvent.clientX, moveEvent.clientY);
      for (const [name, value] of Object.entries(styleOf(at))) surface.style.setProperty(name, value);
    };
    const finish = (): void => {
      endDrag.current?.();
      if (moved) Sound.ui('drop');
      setShares(at);
      local.overlayPositions = {
        ...local.overlayPositions,
        [id]: {
          // Axial up to rc.9 reads the position only where it also finds these two.
          x: Math.round(MARGIN + roomX * at.x),
          y: Math.round(MARGIN + roomY * at.y),
          scaleX: at.x,
          scaleY: at.y,
        },
      };
      saveLocalState();
    };

    const { userSelect, cursor } = document.body.style;
    document.body.style.userSelect = 'none';
    document.body.style.cursor = 'grabbing';
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', finish);
    window.addEventListener('pointercancel', finish);
    endDrag.current = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', finish);
      window.removeEventListener('pointercancel', finish);
      document.body.style.userSelect = userSelect;
      document.body.style.cursor = cursor;
      endDrag.current = null;
    };
  };

  return {
    surfaceRef,
    dragHandleProps: { onPointerDown },
    isPositioned: shares !== null,
    style: shares ? (styleOf(shares) as CSSProperties) : undefined,
  };
}
