import type { SystemResourceResponse } from '../generated/SystemResourceResponse';
import { fmtMem } from '../ui/format';
import type { ConfigView } from '../generated/ConfigView';

/** The heap an Automatic choice aims for; the launch owner may choose less on a busy host. */
export const AUTOMATIC_MEMORY_TARGET_MB = 4096;

/** A global maximum heap of zero means Axial resolves the heap at each launch. */
export function isAutomaticMemory(cfg: Pick<ConfigView, 'max_memory_mb'> | null | undefined): boolean {
  return cfg?.max_memory_mb === 0;
}

export function heapGuidance(
  system: SystemResourceResponse | null,
  cfg: Pick<ConfigView, 'max_memory_mb'> | null | undefined,
) {
  const ceiling = Math.max(2, system?.max_allocatable_gb ?? 32);
  const target = Math.min(AUTOMATIC_MEMORY_TARGET_MB, system?.recommended_max_mb ?? AUTOMATIC_MEMORY_TARGET_MB);
  const initialMb = cfg?.max_memory_mb || Math.max(1024, target);
  const recommended: [number, number] | undefined = system?.recommended_max_mb
    ? [system.recommended_min_mb / 1024, system.recommended_max_mb / 1024]
    : undefined;
  const advice = recommended
    ? `Recommended ${[...new Set(recommended)].map(fmtMem).join(' to ')}.`
    : system
      ? 'Memory is limited. Leave room for the operating system.'
      : 'Memory information unavailable.';
  return { ceiling, recommended, advice, initialMb };
}
