import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { Icon } from '../../ui/Icons';
import { IconButton, Keys } from '../../ui/Atoms';
import { nameOutOfSight } from '../../ui/OwnName';
import { WindowControls } from './WindowControls';
import { StatusIndicator } from '../../activity/StatusIndicator';
import { MusicWidget } from '../../music/MusicWidget';
import { UpdateWidget } from '../../update/UpdateWidget';
import { commandPaletteOpen, goBack, goForward, navigate, route } from '../route';
import { shortcutKeys } from '../shortcuts';
import { launchSessions } from '../../launch/state';
import { instances } from '../../instances/state';
import { hasVisibleUpdate, updateFlow, updateFlowActive } from '../../update/updater';

function assertUnreachable(value: never): never {
  throw new Error(`Unhandled route: ${JSON.stringify(value)}`);
}

type Crumb = { label: string; onClick?: () => void };

/**
 * Where you are: the page's name, which stands nowhere else. A page about one thing carries that thing's name itself,
 * so here stands the way back to where it belongs, and its name only while the large one is out of sight.
 */
function crumbsFor(): Crumb[] {
  const r = route.value;
  const own: Crumb[] = nameOutOfSight.value ? [{ label: nameOutOfSight.value }] : [];
  switch (r.name) {
    case 'home':
      return [{ label: 'Home' }];
    case 'instances':
      return [{ label: 'Instances' }];
    // A targeted Discover shows the instance it is adding to, so the trail says
    // where the content is headed, not just where you are.
    case 'discover': {
      const target = r.target ? instances.value.find((i) => i.id === r.target) : undefined;
      if (!target) return [{ label: 'Discover' }];
      return [
        { label: 'Instances', onClick: () => navigate({ name: 'instances' }) },
        { label: target.name, onClick: () => navigate({ name: 'instance', id: target.id }) },
        { label: 'Discover' },
      ];
    }
    case 'content': {
      const target = r.target ? instances.value.find((i) => i.id === r.target) : undefined;
      const trail = target
        ? [
            { label: 'Instances', onClick: () => navigate({ name: 'instances' }) },
            { label: target.name, onClick: () => navigate({ name: 'instance', id: target.id }) },
          ]
        : [];
      return [...trail, { label: 'Discover', onClick: () => navigate({ name: 'discover', target: r.target }) }, ...own];
    }
    case 'instance': {
      return [{ label: 'Instances', onClick: () => navigate({ name: 'instances' }) }, ...own];
    }
    case 'import':
      return [{ label: 'Instances', onClick: () => navigate({ name: 'instances' }) }, { label: 'Bring over' }];
    case 'dev-lab':
      return [{ label: 'Settings', onClick: () => navigate({ name: 'settings' }) }, { label: 'Dev lab' }];
    case 'downloads':
      return [{ label: 'Downloads' }];
    case 'accounts':
      return [{ label: 'Accounts & skins' }];
    case 'settings':
      return [{ label: 'Settings' }];
    default:
      return assertUnreachable(r);
  }
}

function useWindowCalm(): boolean {
  const [calm, setCalm] = useState(false);
  useEffect(() => {
    const update = (): void => {
      setCalm(document.hidden || !document.hasFocus());
    };
    update();
    window.addEventListener('focus', update);
    window.addEventListener('blur', update);
    document.addEventListener('visibilitychange', update);
    return () => {
      window.removeEventListener('focus', update);
      window.removeEventListener('blur', update);
      document.removeEventListener('visibilitychange', update);
    };
  }, []);
  return calm;
}

export function Topbar(): JSX.Element {
  const calm = useWindowCalm();

  const crumbs = crumbsFor();
  const sessionActive = Object.keys(launchSessions.value).length > 0;
  const flow = updateFlow.value;
  const hasUpdate = hasVisibleUpdate() || updateFlowActive();
  const updateBusy = flow.phase === 'downloading' || flow.phase === 'applying';
  const updateIndeterminate = flow.percent == null || flow.phase === 'applying';
  const updateRatio = flow.percent != null ? Math.min(100, Math.max(0, flow.percent)) / 100 : 0;
  return (
    <div class="cp-topbar cp-drag" data-calm={calm}>
      <div class="cp-topbar-nav cp-nodrag">
        <IconButton icon="arrow-left" tooltip="Back" onClick={goBack} />
        <IconButton icon="arrow-right" tooltip="Forward" onClick={goForward} />
      </div>
      <div class="cp-topbar-crumbs cp-nodrag">
        {crumbs.map((c, i) => (
          <>
            {i > 0 && <Icon name="chevron-right" size={12} />}
            <button
              class="cp-topbar-crumb"
              onClick={c.onClick}
              disabled={!c.onClick}
              aria-current={c.onClick ? undefined : 'page'}
            >
              {c.label}
            </button>
          </>
        ))}
      </div>
      <button
        type="button"
        class="cp-topbar-search cp-nodrag"
        data-sound-silent="true"
        aria-label="Search and jump to"
        onClick={() => {
          commandPaletteOpen.value = true;
        }}
      >
        <Icon name="search" size={13} stroke={2} />
        <span>Search or jump to</span>
        <Keys parts={shortcutKeys('command-palette')} />
      </button>
      <div class="cp-topbar-spacer" />
      <div
        class="cp-topbar-actions cp-nodrag"
        style={
          updateBusy && !updateIndeterminate
            ? ({ '--cp-update-ratio': String(updateRatio) } as JSX.CSSProperties)
            : undefined
        }
      >
        <StatusIndicator />
        <MusicWidget />
        {hasUpdate && (
          <div class="cp-update-collapse" data-collapsed={sessionActive}>
            <UpdateWidget />
          </div>
        )}
      </div>
      <WindowControls />
    </div>
  );
}
