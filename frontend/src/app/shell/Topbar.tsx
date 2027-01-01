import type { CSSProperties, JSX } from 'preact';
import { Icon } from '../../ui/Icons';
import { IconButton, Keys } from '../../ui/Atoms';
import { nameOutOfSight } from '../../ui/OwnName';
import { useWindowCalm } from './window';
import { StatusIndicator } from '../../activity/StatusIndicator';
import { MusicWidget } from '../../music/MusicWidget';
import { UpdateWidget } from '../../update/UpdateWidget';
import { commandPaletteOpen, goBack, goForward, navigate, route } from '../route';
import { shortcutKeys } from '../shortcuts';
import { launchSessions } from '../../launch/state';
import { instances } from '../../instances/state';
import { updateFlow, updateShows } from '../../update/updater';

function assertUnreachable(value: never): never {
  throw new Error(`Unhandled route: ${JSON.stringify(value)}`);
}

type Crumb = { label: string; onClick?: () => void };

const INSTANCES: Crumb = { label: 'Instances', onClick: () => navigate({ name: 'instances' }) };

function trailTo(id: string | undefined): Crumb[] {
  const target = id ? instances.value.find((i) => i.id === id) : undefined;
  return target
    ? [INSTANCES, { label: target.name, onClick: () => navigate({ name: 'instance', id: target.id }) }]
    : [];
}

/**
 * Where you are. A page about one thing carries its name itself, so here stands the way back, and
 * the name only while the large one is out of sight.
 */
function crumbsFor(): Crumb[] {
  const r = route.value;
  const own: Crumb[] = nameOutOfSight.value ? [{ label: nameOutOfSight.value }] : [];
  switch (r.name) {
    case 'home':
      return [{ label: 'Home' }];
    case 'instances':
      return [{ label: 'Instances' }];
    // Discover for one instance shows that instance.
    case 'discover':
      return [...trailTo(r.target), { label: 'Discover' }];
    case 'content':
      return [
        ...trailTo(r.target),
        { label: 'Discover', onClick: () => navigate({ name: 'discover', target: r.target }) },
        ...own,
      ];
    case 'instance':
      return [INSTANCES, ...own];
    case 'import':
      return [INSTANCES, { label: 'Bring over' }];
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

export function Topbar(): JSX.Element {
  const calm = useWindowCalm();

  const crumbs = crumbsFor();
  const sessionActive = Object.keys(launchSessions.value).length > 0;
  const flow = updateFlow.value;
  const updateRatio =
    flow.phase === 'downloading' && flow.percent != null ? Math.min(100, Math.max(0, flow.percent)) / 100 : null;
  return (
    <div class="cp-topbar cp-drag" data-calm={calm}>
      <div class="cp-topbar-nav cp-nodrag">
        <IconButton icon="arrow-left" tooltip="Back" onClick={goBack} />
        <IconButton icon="arrow-right" tooltip="Forward" onClick={goForward} />
      </div>
      <div class="cp-topbar-crumbs">
        {crumbs.map((c, i) => (
          <>
            {i > 0 && <Icon name="chevron-right" size={12} />}
            {c.onClick ? (
              <button class="cp-topbar-crumb" onClick={c.onClick}>
                {c.label}
              </button>
            ) : (
              <span class="cp-topbar-crumb" aria-current="page">
                {c.label}
              </span>
            )}
          </>
        ))}
      </div>
      <button
        type="button"
        class="cp-topbar-search cp-nodrag"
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
        style={updateRatio !== null ? ({ '--cp-update-ratio': String(updateRatio) } as CSSProperties) : undefined}
      >
        <StatusIndicator />
        <MusicWidget />
        {updateShows() && (
          <div class="cp-update-collapse" data-collapsed={sessionActive}>
            <UpdateWidget />
          </div>
        )}
      </div>
    </div>
  );
}
