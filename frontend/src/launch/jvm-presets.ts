import { useEffect } from 'preact/hooks';
import { cachedView, listViews } from '../create/catalog';
import type { PresetOption } from '../generated/PresetOption';

/** `refused`: Launch would not start with it, and `detail` says why. */
export type OfferedPreset = PresetOption & { refused: boolean };

/**
 * The presets that suit a Minecraft version, or every version when none is named. A saved one that doesn't suit it
 * stays listed and says so, because Launch refuses it.
 */
export function useJvmPresets({ version, saved }: { version?: string; saved?: string }): OfferedPreset[] {
  useEffect(() => listViews(['vanilla']), []);
  const view = cachedView('vanilla');
  const java = view?.versions.find((row) => row.minecraft_version_id === version)?.java;
  const suits = (option: PresetOption): boolean => !option.java || (!!java && option.java.includes(java));
  const misfit = version
    ? "This preset doesn't work with this Minecraft version."
    : "Some Minecraft versions don't start with this preset.";
  return (view?.preset_options ?? [])
    .filter((option) => option.id && (option.id === saved || suits(option)))
    .map((option) => {
      const refused = !suits(option) && (!!java || !version);
      return { ...option, refused, detail: refused ? misfit : option.detail };
    });
}
