import type { JSX } from 'preact';
import { Toggle } from '../ui/Atoms';
import type { Preferences } from './finish';

const PREFERENCES: { key: keyof Preferences; label: string; detail: string }[] = [
  { key: 'discord', label: 'Discord activity', detail: 'Show when you’re playing, without sharing where.' },
  {
    key: 'telemetry',
    label: 'Anonymous usage stats',
    detail: 'Feature use and launch success. Never your name, files or servers.',
  },
];

export function Privacy({
  preferences,
  onChange,
  disabled,
}: {
  preferences: Preferences;
  onChange: (preferences: Preferences) => void;
  disabled: boolean;
}): JSX.Element {
  return (
    <div class="cp-ob-prefs">
      {PREFERENCES.map(({ key, label, detail }) => (
        <label key={key}>
          <Toggle
            disabled={disabled}
            on={preferences[key]}
            ariaLabel={label}
            onChange={() => onChange({ ...preferences, [key]: !preferences[key] })}
          />
          <span>
            {label}
            <span class="cp-ob-detail">{detail}</span>
          </span>
        </label>
      ))}
    </div>
  );
}
