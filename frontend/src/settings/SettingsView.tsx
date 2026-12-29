import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { resetViewScroll } from '../app/route';
import { devMode } from '../app/store';
import { Tabs, type TabItem } from '../ui/Atoms';
import { Page, PageTop } from '../ui/Page';
import { AboutSettingsSection } from './AboutSettingsSection';
import { DevActions } from './DevActions';
import { GameSettings } from './GameSettings';
import { LauncherSettings } from './LauncherSettings';

type Section = 'game' | 'launcher' | 'about';

const SECTIONS: TabItem<Section>[] = [
  { id: 'game', label: 'Game', icon: 'cube' },
  { id: 'launcher', label: 'Launcher', icon: 'palette' },
  { id: 'about', label: 'About', icon: 'info' },
];

export function SettingsView(): JSX.Element {
  const [section, setSection] = useState<Section>('game');
  return (
    <Page>
      <PageTop>
        <Tabs
          lead
          tabs={SECTIONS}
          active={section}
          label="Settings sections"
          onSelect={(id) => {
            setSection(id);
            resetViewScroll();
          }}
        />
      </PageTop>
      <div key={section} class="cp-settings" role="tabpanel">
        {section === 'game' && <GameSettings />}
        {section === 'launcher' && <LauncherSettings />}
        {section === 'about' && <AboutSettingsSection />}
        {section === 'about' && devMode.value && <DevActions />}
      </div>
    </Page>
  );
}
