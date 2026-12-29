import { getInterfacePreferences, saveInterfacePreferences } from '../settings/api';
import { toast } from './toast';

/** A page of the launcher. */
export type InterfaceRoute =
  | { name: 'home' | 'instances' | 'downloads' | 'import' | 'accounts' | 'settings' | 'dev-lab' }
  | { name: 'instance'; id: string }
  | { name: 'discover'; target?: string }
  | { name: 'content'; id: string; target?: string };

export interface ShortcutBinding {
  key: string;
  ctrl?: boolean;
  shift?: boolean;
  alt?: boolean;
  meta?: boolean;
}

export interface OverlayPosition {
  x: number;
  y: number;
  scaleX?: number;
  scaleY?: number;
}

/** What the interface remembers for itself. The backend only keeps it. */
export interface LocalPreferences {
  theme: string;
  customHue: number;
  customVibrancy: number;
  lightness: number;
  sounds: boolean;
  hideSkinNametag: boolean;
  instancesAs: 'grid' | 'list';
  selectedSkin: string;
  selectedSkinsByAccount: Record<string, string>;
  shortcuts: Record<string, ShortcutBinding>;
  overlayPositions: Record<string, OverlayPosition>;
  dismissedUpdateVersion: string;
  /** How often the user has done each counted thing. */
  habits: Record<string, number>;
  /** Cautions the user asked not to be shown again. */
  quietCautions: string[];
  route: InterfaceRoute;
}

export const defaults: LocalPreferences = {
  theme: 'obsidian',
  customHue: 140,
  customVibrancy: 100,
  lightness: 0,
  sounds: true,
  hideSkinNametag: false,
  instancesAs: 'grid',
  selectedSkin: '',
  selectedSkinsByAccount: {},
  shortcuts: {},
  overlayPositions: {},
  dismissedUpdateVersion: '',
  habits: {},
  quietCautions: [],
  route: { name: 'home' },
};

/** Changes replace a field, never what is inside it, so the defaults stay as they are. */
export const local: LocalPreferences = { ...defaults };

const SAVE_DELAY_MS = 250;
let loaded = false;
let timer: ReturnType<typeof setTimeout> | undefined;
let saving: Promise<void> = Promise.resolve();

export async function loadLocalState(): Promise<void> {
  if (loaded) return;
  Object.assign(local, await getInterfacePreferences());
  loaded = true;
}

/** Saves everything a moment after the last change. The last write wins. */
export function saveLocalState(): void {
  // Until it is loaded, what is stored knows more than this window.
  if (!loaded) return;
  clearTimeout(timer);
  timer = setTimeout(() => void flushLocalState(), SAVE_DELAY_MS);
}

/** Saves what still waits, and returns when it is stored. */
export function flushLocalState(): Promise<void> {
  if (timer !== undefined) {
    clearTimeout(timer);
    timer = undefined;
    saving = saving
      .then(() => saveInterfacePreferences(local))
      .catch(() => void toast('Could not save interface preferences', 'err'));
  }
  return saving;
}
