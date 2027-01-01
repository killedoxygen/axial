import { signal } from '@preact/signals';
import { defaults, local, saveLocalState } from './local-state';
import { PRESET_HUES } from './tokens';

const chosenHue = (): number => PRESET_HUES[local.theme] ?? local.customHue;

/** The accent's hue. Every colour in `base.css` follows from it. */
export const accentHue = signal(chosenHue());

/** Shows a hue while it is being chosen. Nothing is kept. */
export function previewHue(hue: number): void {
  document.documentElement.style.setProperty('--hue', String(hue));
}

/** The accent the user has chosen before, without a sound. */
export function restoreTheme(): void {
  accentHue.value = chosenHue();
  previewHue(accentHue.value);
}

export function applyTheme(theme: string, hue: number): void {
  local.theme = theme;
  if (theme === 'custom') local.customHue = hue;
  restoreTheme();
  saveLocalState();
}

export function resetThemeToDefault(): void {
  applyTheme(defaults.theme, defaults.customHue);
}
