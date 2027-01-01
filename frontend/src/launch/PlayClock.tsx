import type { JSX } from 'preact';
import { useNowTicker } from '../ui/use-now';

function fmtElapsed(startedAt: string | undefined, now: number): string {
  const start = startedAt ? Date.parse(startedAt) : NaN;
  if (!Number.isFinite(start)) return '0:00';
  const secs = Math.max(0, Math.floor((now - start) / 1000));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const r = String(secs % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`;
}

/** Ticks by itself, so that the page isn't drawn every second. */
export function PlayClock({ since }: { since?: string }): JSX.Element {
  const now = useNowTicker(true);
  return <span class="cp-instance-clock">{fmtElapsed(since, now)}</span>;
}
