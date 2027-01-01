import type { ComponentChildren, JSX, TargetedPointerEvent } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { Sound } from '../app/sound';

export function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

export function snapToStep(value: number, min: number, max: number, step: number): number {
  const safeStep = step > 0 ? step : 1;
  const snapped = Math.round((value - min) / safeStep) * safeStep + min;
  const decimals = Math.max(0, `${safeStep}`.split('.')[1]?.length ?? 0);
  return Number(clamp(snapped, min, max).toFixed(decimals));
}

/** A slider has at most this many notches that are heard. */
const NOTCHES = 16;

type ZoneTone = 'low' | 'sweet' | 'high' | 'extreme';

/** The scale in bands around a recommended span: below it, in it, above it, and the last stretch. */
function zones(
  recommended: [number, number],
  min: number,
  max: number,
): { from: number; to: number; tone: ZoneTone }[] {
  const low = clamp(recommended[0], min, max);
  const high = clamp(recommended[1], low, max);
  const extreme = clamp(max - (max - min) * 0.18, high, max);
  return [
    { from: min, to: low, tone: 'low' as const },
    { from: low, to: high, tone: 'sweet' as const },
    { from: high, to: extreme, tone: 'high' as const },
    { from: extreme, to: max, tone: 'extreme' as const },
  ].filter((zone) => zone.to > zone.from);
}

/**
 * The one slider. Its thumb follows the pointer exactly while it is dragged and settles on the nearest step when let
 * go; the value it reports is always a step. The thumb's place is published as a ratio, `--r`, for whatever the
 * track draws. Keys go to a hidden native range input.
 */
export function Slider({
  value,
  min = 0,
  max = 100,
  step = 1,
  onChange,
  onCommit,
  recommended,
  ariaLabel,
  class: className,
  track,
}: {
  value: number;
  min?: number;
  max?: number;
  step?: number;
  onChange: (value: number) => void;
  onCommit?: (value: number) => void;
  /** Tints the track around this span. */
  recommended?: [number, number];
  ariaLabel?: string;
  class?: string;
  /** Drawn in place of the filled line. */
  track?: ComponentChildren;
}): JSX.Element {
  const range = Math.max(1e-9, max - min);
  const ratio = (at: number): number => (clamp(at, min, max) - min) / range;
  const input = useRef<HTMLInputElement | null>(null);
  const [drag, setDrag] = useState<number | null>(null);

  const move = (raw: number, commit: boolean): void => {
    const next = snapToStep(raw, min, max, step);
    if (next !== value) {
      const notches = Math.min(NOTCHES, range / step);
      if (next === min || next === max) Sound.ui('stop');
      else if (Math.floor(ratio(next) * notches) !== Math.floor(ratio(value) * notches)) Sound.ui('notch');
      onChange(next);
    }
    if (commit) onCommit?.(next);
  };
  const pointAt = (event: TargetedPointerEvent<HTMLElement>): number => {
    const rect = event.currentTarget.getBoundingClientRect();
    return clamp((event.clientX - rect.left) / Math.max(1, rect.width), 0, 1);
  };
  const follow = (event: TargetedPointerEvent<HTMLElement>): void => {
    const at = pointAt(event);
    setDrag(at);
    move(min + at * range, false);
  };
  const release = (event: TargetedPointerEvent<HTMLElement>): void => {
    if (drag === null) return;
    move(min + pointAt(event) * range, true);
    setDrag(null);
  };

  return (
    <div
      class={className ? `cp-slider ${className}` : 'cp-slider'}
      data-dragging={drag === null ? undefined : 'true'}
      style={{ '--r': drag ?? ratio(value) }}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        input.current?.focus();
        follow(event);
      }}
      onPointerMove={(event) => {
        if (drag !== null) follow(event);
      }}
      onPointerUp={release}
      onPointerCancel={release}
    >
      <div class="cp-slider-track">
        {recommended &&
          zones(recommended, min, max).map((zone) => (
            <div
              key={zone.tone}
              class="cp-slider-zone"
              data-tone={zone.tone}
              style={{
                left: `${((zone.from - min) / range) * 100}%`,
                width: `${((zone.to - zone.from) / range) * 100}%`,
              }}
            />
          ))}
        {track ?? <div class="cp-slider-fill" />}
      </div>
      <input
        ref={input}
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        aria-label={ariaLabel}
        onInput={(event) => move(parseFloat(event.currentTarget.value), false)}
        onChange={(event) => move(parseFloat(event.currentTarget.value), true)}
      />
      <div class="cp-slider-thumb" />
    </div>
  );
}
