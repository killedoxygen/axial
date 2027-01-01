import type { JSX } from 'preact';
import { offers } from '../app/store';
import { Toggle } from '../ui/Atoms';
import type { Preferences } from './finish';

const PREFERENCES: { key: 'discord' | 'telemetry'; label: string }[] = [
  { key: 'discord', label: 'Discord activity' },
  { key: 'telemetry', label: 'Anonymous usage stats' },
];

export function Privacy({
  preferences,
  onChange,
}: {
  preferences: Preferences;
  onChange: (preferences: Preferences) => void;
}): JSX.Element | null {
  const offered = PREFERENCES.filter(({ key }) => offers.value[key]);
  if (offered.length === 0) return null;
  return (
    <div class="cp-ob-prefs">
      {offered.map(({ key, label }) => (
        <label key={key}>
          <Toggle
            on={preferences[key]}
            ariaLabel={label}
            onChange={() => onChange({ ...preferences, [key]: !preferences[key] })}
          />
          {label}
        </label>
      ))}
    </div>
  );
}
