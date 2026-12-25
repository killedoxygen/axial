import { signal } from '@preact/signals';
import { defaults, local, saveLocalState } from './local-state';
import { Sound } from './sound';
import { buildTheme, neutralVars, PRESET_HUES, type Theme, wrapHue } from './tokens';
import { windowSetResizeBackground } from '../platform/native';

const initialThemeHue = local.theme === 'custom' ? local.customHue : (PRESET_HUES[local.theme] ?? local.customHue);

export const themeSignal = signal<Theme>(
  buildTheme({
    dark: local.lightness < 50,
    hue: initialThemeHue,
    vibrancy: local.customVibrancy,
  }),
);

let lastNativeResizeBackgroundDark: boolean | null = null;

function syncNativeResizeBackground(dark: boolean): void {
  if (lastNativeResizeBackgroundDark === dark) return;
  lastNativeResizeBackgroundDark = dark;
  windowSetResizeBackground(dark).catch(() => {
    lastNativeResizeBackgroundDark = null;
  });
}

function chromaFor(vibrancy: number): number {
  return (0.14 * Math.max(0, Math.min(100, vibrancy))) / 100;
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function signedHueDelta(from: number, to: number): number {
  return ((wrapHue(to) - wrapHue(from) + 540) % 360) - 180;
}

function applyLogoCssVars(set: (k: string, v: string) => void, hue: number, vibrancy: number): void {
  const hueDelta = signedHueDelta(140, hue);
  const saturation = clamp(vibrancy, 35, 100) / 100;
  const neutral = Math.abs(hueDelta) < 0.1 && saturation === 1;
  set('--logo-filter', neutral ? 'none' : `hue-rotate(${hueDelta}deg) saturate(${saturation})`);
}

function applyCssVars(hue: number, dark: boolean, vibrancy: number, deferLogo = false): void {
  const el = document.documentElement;
  const C = chromaFor(vibrancy);
  const Cf = 0.15 * Math.max(0.6, vibrancy / 100);
  const L = dark ? 0.78 : 0.62;
  const Lf = dark ? 0.58 : 0.52;

  const set = (k: string, v: string): void => el.style.setProperty(k, v);

  // The neutral ramp follows the accent hue at low chroma so every surface harmonizes with the chosen accent.
  for (const [name, value] of Object.entries(neutralVars(dark, hue))) set(name, value);

  set('--accent', `oklch(${L} ${C} ${hue})`);
  set('--accent-strong', `oklch(${L - 0.08} ${C} ${hue})`);
  set('--accent-hover', `oklch(${Math.min(0.99, L + 0.04)} ${C} ${hue})`);
  set('--accent-fill', `oklch(${Lf} ${Cf} ${hue})`);
  set('--accent-fill-hover', `oklch(${Lf + 0.05} ${Cf} ${hue})`);
  set('--accent-on', `oklch(${dark ? 0.985 : 0.99} 0.015 ${hue})`);
  set('--accent-soft', `oklch(${L} ${C} ${hue} / 0.16)`);
  set('--accent-softer', `oklch(${L} ${C} ${hue} / 0.08)`);
  set('--accent-line', `oklch(${L} ${C} ${hue} / 0.28)`);
  if (!deferLogo) applyLogoCssVars(set, hue, vibrancy);

  el.setAttribute('data-color-mode', dark ? 'dark' : 'light');
}

interface ApplyOptions {
  feedback?: () => void;
  silent?: boolean;
  vibrancy?: number;
  lightness?: number;
  deferLogo?: boolean;
  transient?: boolean;
}

export function applyTheme(theme: string, hue: number | null, options: ApplyOptions = {}): void {
  const { silent = false } = options;
  const transient = options.transient === true;

  const lt = options.lightness ?? local.lightness;
  const vibrancy = options.vibrancy ?? local.customVibrancy;
  const dark = lt < 50;

  let resolvedHue: number;
  if (theme === 'custom') {
    resolvedHue = hue ?? local.customHue;
    if (!transient) {
      local.customHue = resolvedHue;
      local.customVibrancy = vibrancy;
    }
  } else {
    resolvedHue = PRESET_HUES[theme] ?? local.customHue;
  }

  applyCssVars(resolvedHue, dark, vibrancy, options.deferLogo === true);
  if (transient) return;

  themeSignal.value = buildTheme({ dark, hue: resolvedHue, vibrancy });
  syncNativeResizeBackground(dark);

  local.theme = theme;
  local.lightness = lt;

  if (silent) return;
  saveLocalState();
  (options.feedback ?? (() => Sound.ui('theme')))();
}

export type ThemeMode = 'dark' | 'light';

/** Why a theme mode cannot be chosen yet, or null when it can. Every entrypoint asks here. */
export function themeModeUnavailable(mode: ThemeMode): string | null {
  return mode === 'light' ? 'In development' : null;
}

/** Switches the theme mode when it is available; returns whether it changed. */
export function setThemeMode(mode: ThemeMode): boolean {
  if (themeModeUnavailable(mode)) return false;
  applyTheme(local.theme || 'custom', local.customHue, {
    vibrancy: local.customVibrancy,
    lightness: mode === 'light' ? 60 : 0,
  });
  return true;
}

export function resetThemeToDefault(): void {
  const nextTheme = defaults.theme;
  const nextHue = defaults.customHue;
  const nextVibrancy = defaults.customVibrancy;
  const nextLightness = defaults.lightness;
  const nextDark = nextLightness < 50;

  applyCssVars(nextHue, nextDark, nextVibrancy);
  themeSignal.value = buildTheme({ dark: nextDark, hue: nextHue, vibrancy: nextVibrancy });
  syncNativeResizeBackground(nextDark);

  local.theme = nextTheme;
  local.customHue = nextHue;
  local.customVibrancy = nextVibrancy;
  local.lightness = nextLightness;

  saveLocalState();
  Sound.ui('theme');
}
