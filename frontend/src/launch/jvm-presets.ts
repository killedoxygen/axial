import { useEffect } from 'preact/hooks';
import { cachedView, listViews } from '../create/catalog';
import type { CreateView } from '../generated/CreateView';
import type { PresetOption } from '../generated/PresetOption';

/** `refused`: Launch would not start with it, and `detail` says why. */
export type OfferedPreset = PresetOption & { refused: boolean };

/**
 * The presets that suit a Minecraft version, or every version when none is named. A saved one that doesn't suit it
 * stays listed and says so, because Launch refuses it.
 */
export function offeredPresets(
  view: CreateView | null,
  { version, saved, global }: { version?: string; saved?: string; global?: string },
): OfferedPreset[] {
  const options = view?.preset_options ?? [];
  const java = view?.versions.find((row) => row.minecraft_version_id === version)?.java;
  const suits = (option: PresetOption): boolean => !option.java || (!!java && option.java.includes(java));
  const inherited = options.find((option) => option.id && option.id === global);
  const misfit = version
    ? "This preset doesn't work with this Minecraft version."
    : "Some Minecraft versions don't start with this preset.";
  return options
    .filter((option) => option.id === saved || suits(option))
    .map((option) => {
      const effective = (!option.id && inherited) || option;
      const refused = !suits(effective) && (!!java || !version);
      return {
        ...option,
        refused,
        label: effective === option ? option.label : `Global (${effective.label})`,
        detail: refused ? misfit : effective.detail,
      };
    });
}

export function useJvmPresets(scope: { version?: string; saved?: string; global?: string }): OfferedPreset[] {
  useEffect(() => listViews(['vanilla']), []);
  return offeredPresets(cachedView('vanilla'), scope);
}
