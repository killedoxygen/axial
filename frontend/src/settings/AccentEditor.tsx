import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Button } from '../ui/Atoms';
import { Icon } from '../ui/Icons';
import { Slider } from '../ui/Slider';
import { ThemeTiles } from '../ui/SettingsSheet';
import { applyTheme, resetThemeToDefault, setThemeMode, themeModeUnavailable, type ThemeMode } from '../app/theme';
import { defaults, local } from '../app/local-state';
import { PRESET_HUES } from '../app/tokens';
import { useTheme } from '../app/use-theme';

export function ThemeChoice(): JSX.Element {
  const mode: ThemeMode = useTheme().dark ? 'dark' : 'light';
  return (
    <ThemeTiles<ThemeMode>
      value={mode}
      ariaLabel="Theme mode"
      onChange={(next) => void setThemeMode(next)}
      options={[
        { value: 'dark', label: 'Dark', disabledReason: themeModeUnavailable('dark') ?? undefined },
        { value: 'light', label: 'Light', disabledReason: themeModeUnavailable('light') ?? undefined },
      ]}
    />
  );
}

export function AccentField({
  compact = false,
  feedback,
}: {
  /** Without Reset, for onboarding. */
  compact?: boolean;
  feedback?: (hue: number) => void;
} = {}): JSX.Element {
  useTheme();
  const [customOpen, setCustomOpen] = useState(compact && local.theme === 'custom');

  const initialHue = PRESET_HUES[local.theme] ?? local.customHue;
  const [hue, setHue] = useState<number>(initialHue);
  const latest = useRef(initialHue);
  const previewFrame = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (previewFrame.current != null) cancelAnimationFrame(previewFrame.current);
    };
  }, []);

  const schedulePreview = (): void => {
    if (previewFrame.current != null) return;
    previewFrame.current = requestAnimationFrame(() => {
      previewFrame.current = null;
      setHue(latest.current);
      applyTheme('custom', latest.current, {
        vibrancy: local.customVibrancy,
        lightness: local.lightness,
        silent: true,
        transient: true,
      });
    });
  };

  const commit = (id: string, value: number): void => {
    if (previewFrame.current != null) {
      cancelAnimationFrame(previewFrame.current);
      previewFrame.current = null;
    }
    if (id !== 'custom') setCustomOpen(false);
    latest.current = value;
    setHue(value);
    applyTheme(id, value, { feedback: feedback && (() => feedback(value)) });
  };

  const resetToDefault = (): void => {
    latest.current = defaults.customHue;
    setHue(defaults.customHue);
    resetThemeToDefault();
  };

  const onDrag = (h: number): void => {
    latest.current = h;
    schedulePreview();
  };

  return (
    <div class="cp-accent">
      <div class="cp-accent-presets" role="group" aria-label="Accent presets">
        {Object.entries(PRESET_HUES).map(([id, h]) => (
          <button
            key={id}
            type="button"
            class="cp-swatch"
            data-active={local.theme === id}
            aria-pressed={local.theme === id}
            data-sound-silent={feedback ? true : undefined}
            aria-label={id}
            title={id}
            style={{ ['--hue' as string]: h }}
            onClick={() => commit(id, h)}
          >
            {compact && local.theme === id && <Icon name="check" size={16} stroke={2.6} />}
          </button>
        ))}
        {compact && (
          <button
            type="button"
            class="cp-swatch cp-swatch-custom"
            aria-label="Custom color"
            title="Custom color"
            aria-expanded={customOpen}
            aria-pressed={local.theme === 'custom'}
            data-active={local.theme === 'custom'}
            onClick={() => setCustomOpen(!customOpen)}
          >
            <Icon name="palette" size={17} />
          </button>
        )}
      </div>
      {(!compact || customOpen) && (
        <Slider
          class="cp-hue"
          value={hue}
          min={0}
          max={360}
          sound="hue"
          ariaLabel="Accent hue"
          onChange={onDrag}
          onCommit={(value) => commit('custom', value)}
        />
      )}
      {!compact && (
        <Button variant="ghost" onClick={resetToDefault}>
          Reset
        </Button>
      )}
    </div>
  );
}
