import type { JSX } from 'preact';
import { SettingRow, SettingsSection } from '../ui/SettingsSheet';
import { AccentField } from './AccentEditor';

export function AppearanceSection(): JSX.Element {
  return (
    <SettingsSection>
      <SettingRow title="Accent">
        <AccentField />
      </SettingRow>
    </SettingsSection>
  );
}
