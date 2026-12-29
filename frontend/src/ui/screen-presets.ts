// Resolution presets derived from the current display in physical pixels.
// The standard Screen API does not require permission; do not use the Window
// Management API here because merely querying it prompts users for access to
// manage windows across every attached display.

export interface ScreenSize {
  w: number;
  h: number;
}

export interface WindowPresetSpec {
  id: string;
  label: string;
  w: number;
  h: number;
}

const CANDIDATES: WindowPresetSpec[] = [
  { id: 'hd', label: '720p', w: 1280, h: 720 },
  { id: 'fhd', label: '1080p', w: 1920, h: 1080 },
  { id: 'qhd', label: '1440p', w: 2560, h: 1440 },
  { id: '3k', label: '1800p', w: 3200, h: 1800 },
  { id: '4k', label: '4K', w: 3840, h: 2160 },
  { id: '5k', label: '5K', w: 5120, h: 2880 },
];

/** What Minecraft itself opens with. */
const GAME_DEFAULT: WindowPresetSpec = { id: 'default', label: 'Default', w: 854, h: 480 };

function detectMaxScreenSize(): ScreenSize {
  const dpr = window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
  const sw = window.screen?.width ?? 1920;
  const sh = window.screen?.height ?? 1080;
  return { w: Math.round(sw * dpr), h: Math.round(sh * dpr) };
}

/** The game's own first, then the sizes this screen has room for, small to large. */
export function buildWindowPresets(max = detectMaxScreenSize()): WindowPresetSpec[] {
  return [GAME_DEFAULT, ...CANDIDATES.filter((p) => p.w <= max.w && p.h <= max.h)];
}
