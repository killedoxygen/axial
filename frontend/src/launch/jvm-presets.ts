import { useEffect } from 'preact/hooks';
import { cachedView, listViews } from '../create/catalog';
import type { PresetOption } from '../generated/PresetOption';

export function useJvmPresets(): PresetOption[] {
  useEffect(() => listViews(['vanilla']), []);
  return cachedView('vanilla')?.preset_options ?? [];
}

export function instancePresets(options: PresetOption[], globalId?: string): PresetOption[] {
  const inherited = globalId && options.find((option) => option.id === globalId);
  if (!inherited) return options;
  return options.map((option) =>
    option.id ? option : { ...option, label: `Global (${inherited.label})`, detail: inherited.detail },
  );
}

export function normalizeJvmPreset(value: string | undefined, options: PresetOption[]): string {
  const trimmed = (value ?? '').trim();
  if (options.length === 0) return trimmed;
  return options.some((option) => option.id === trimmed) ? trimmed : '';
}
