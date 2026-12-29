import { signal } from '@preact/signals';
import { defaults, local, saveLocalState } from './local-state';
import { Sound } from './sound';
import { PRESET_HUES } from './tokens';

/** The accent's hue. Every colour in `base.css` follows from it. */
export const accentHue = signal(PRESET_HUES[local.theme] ?? local.customHue);

function paint(hue: number): void {
  document.documentElement.style.setProperty('--hue', String(hue));
}

/** Shows a hue while it is being chosen. Nothing is kept. */
export function previewHue(hue: number): void {
  paint(hue);
}

/** The accent the user has chosen before, without a sound. */
export function restoreTheme(): void {
  accentHue.value = PRESET_HUES[local.theme] ?? local.customHue;
  paint(accentHue.value);
}

export function applyTheme(theme: string, hue: number, feedback: () => void = () => Sound.ui('theme')): void {
  local.theme = theme;
  if (theme === 'custom') local.customHue = hue;
  restoreTheme();
  saveLocalState();
  feedback();
}

export function resetThemeToDefault(): void {
  applyTheme(defaults.theme, defaults.customHue);
}
