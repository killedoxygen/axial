import type { ComponentChildren, JSX } from 'preact';
import { Slider } from './Slider';
import { fmtMem } from './format';

/** The smallest heap that can be set. */
const FLOOR_GB = 1;

/**
 * How much memory, then one block per GB up to the ceiling as the slider's own track: what is lit follows the
 * handle exactly, so it never lags while it is dragged.
 */
export function MemoryField({
  value,
  ceiling: limit,
  recommended,
  children,
  onChange,
  onCommit,
}: {
  value: number;
  ceiling: number;
  recommended?: [number, number];
  /** What stands beside the amount. */
  children?: ComponentChildren;
  onChange: (gb: number) => void;
  onCommit: (gb: number) => void;
}): JSX.Element {
  const ceiling = Math.min(32, limit);
  const recMax = recommended?.[1] ?? ceiling;
  const highBound = Math.min(ceiling, Math.max(recMax, ceiling * 0.75));
  const blocks = Math.round(ceiling);
  const zone = (gb: number): 'err' | 'warn' | undefined => (gb > highBound ? 'err' : gb > recMax ? 'warn' : undefined);
  /** The blocks, drawn once unlit and once lit. The handle's place cuts the lit ones. */
  const strip = (layer: 'off' | 'lit'): JSX.Element => (
    <div class="cp-memfield-blocks" data-layer={layer}>
      {Array.from({ length: blocks }, (_, i) => (
        <i key={i}>
          <b data-zone={zone(i + 0.25)} />
          <b data-zone={zone(i + 0.75)} />
        </i>
      ))}
    </div>
  );

  return (
    <div class="cp-memfield" role="group" aria-label="Memory">
      <div class="cp-memfield-readout">
        <strong>{fmtMem(value)}</strong>
        <span>memory</span>
        {children}
        {value > recMax && <em data-zone={zone(value)}>Up to {fmtMem(recMax)} is recommended on this computer</em>}
      </div>
      <div class="cp-memfield-gauge" style={{ '--blocks': blocks }}>
        <Slider
          value={value}
          max={ceiling}
          step={0.5}
          sound="memory"
          onChange={(gb) => onChange(Math.max(FLOOR_GB, gb))}
          onCommit={(gb) => onCommit(Math.max(FLOOR_GB, gb))}
          ariaLabel="Memory in gigabytes"
          track={
            <>
              {strip('off')}
              {strip('lit')}
            </>
          }
        />
      </div>
    </div>
  );
}
