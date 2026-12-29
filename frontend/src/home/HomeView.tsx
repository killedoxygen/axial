import type { JSX } from 'preact';
import { InstanceFacts, SessionChip } from '../ui/InstanceFacts';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Button, Chip } from '../ui/Atoms';
import { Face } from '../ui/Face';
import { Icon } from '../ui/Icons';
import { NewInstanceCard } from '../ui/InstanceCard';
import { InstanceTile } from '../ui/InstanceVisual';
import { Vista, warmVistas } from '../vista/Vista';
import { activeAccount } from '../accounts/snapshot';
import { instances } from '../instances/state';
import { fmtRelative } from '../ui/format';
import { recentDestinations } from '../launch/api';
import type { QuickPlay } from '../generated/QuickPlay';
import { launchActionOf } from '../launch/action';
import { launchGame, quickPlay, warmGame } from '../launch/controller';
import { navigate, openCreate } from '../app/route';
import { config } from '../settings/state';
import { launchSessions, launchState } from '../launch/state';
import { instanceInstallStatus } from '../install/status';
import { joinServer, openInstanceContextMenu } from '../instances/detail/instance-menu';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

const GAP = 28;
const SHELF_LIMIT = 6;

function greetingFor(date: Date): string {
  const h = date.getHours();
  if (h < 5) return 'Still up';
  if (h < 12) return 'Good morning';
  if (h < 18) return 'Good afternoon';
  return 'Good evening';
}

/** Last played first; the first leads Home. */
function recentFirst(all: EnrichedInstance[]): EnrichedInstance[] {
  const played = (inst: EnrichedInstance): number =>
    inst.last_played_at ? new Date(inst.last_played_at).getTime() : 0;
  return [...all].sort((a, b) => played(b) - played(a));
}

export async function warmHome(): Promise<void> {
  if (instances.value.length) await warmVistas();
}

function PlayButton({ instanceId }: { instanceId: string }): JSX.Element {
  return (
    <Button
      size="lg"
      icon="play"
      sound="launchPress"
      busy={launchState.value.status === 'preparing'}
      onClick={() => void launchGame(instanceId)}
    >
      Play
    </Button>
  );
}

function Destinations({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const [targets, setTargets] = useState<QuickPlay[]>([]);
  useEffect(() => {
    let current = true;
    void recentDestinations(inst.id, inst.version_id)
      .then((items) => {
        if (current) setTargets(items);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [inst.id, inst.version_id, inst.revision]);
  return (
    <>
      {targets.map((target) => (
        <Button
          key={target.kind}
          size="lg"
          variant="secondary"
          title={target.kind === 'world' ? target.name : target.address}
          sound="launchPress"
          disabled={launchState.value.status === 'preparing'}
          onClick={() => void quickPlay(inst, target)}
        >
          {target.kind === 'world' ? 'Continue world' : 'Rejoin server'}
        </Button>
      ))}
    </>
  );
}

/** The last-played instance: its name as display type, its facts, and the way in. */
function Lead({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const session = launchSessions.value[inst.id];
  const install = instanceInstallStatus(inst);
  const action = launchActionOf(inst);
  const open = (): void => navigate({ name: 'instance', id: inst.id });
  const canPlay = action.primary_action === 'launch' && !session && !install.installing;
  const warmId = canPlay && !Object.keys(launchSessions.value).length ? inst.id : undefined;
  useEffect(() => warmGame(warmId), [warmId, inst.version_id, inst.revision]);
  // Just after an install the instance is still as it was before it; it stays busy until it is re-read.
  const busy = install.installing || (install.settling && action.primary_action === 'install');
  return (
    <section class="cp-home-lead" aria-label={inst.name} onContextMenu={(e) => openInstanceContextMenu(e, inst)}>
      <h2 class="cp-home-name" title={inst.name}>
        {inst.name}
      </h2>
      <div class="cp-chips">
        <InstanceFacts inst={inst} />
        {session ? (
          <SessionChip session={session} />
        ) : install.installing ? (
          <Chip tone="accent" icon={install.state === 'queued' ? 'clock' : 'download'}>
            {install.state === 'queued' ? 'Queued' : 'Installing'}
          </Chip>
        ) : (
          <Chip icon="clock">{inst.last_played_at ? fmtRelative(inst.last_played_at) : 'Not played yet'}</Chip>
        )}
      </div>
      <div class="cp-home-actions">
        {canPlay ? (
          <>
            <PlayButton instanceId={inst.id} />
            {action.quick_play && (
              <Destinations key={JSON.stringify([inst.id, inst.version_id, inst.revision])} inst={inst} />
            )}
            {action.quick_play && (
              <Button size="lg" variant="secondary" onClick={() => void joinServer(inst)}>
                Join server
              </Button>
            )}
            <Button size="lg" variant="secondary" onClick={open}>
              Open
            </Button>
          </>
        ) : (
          <Button
            size="lg"
            icon={session || busy ? undefined : action.primary_action === 'wait' ? 'clock' : 'download'}
            onClick={open}
          >
            {session || busy ? 'Open' : action.label}
          </Button>
        )}
      </div>
    </section>
  );
}

/** One shelf of the other instances' tiles, as many as fit, then the way to add one. */
function Shelf({ list, total }: { list: EnrichedInstance[]; total: number }): JSX.Element {
  const rowRef = useRef<HTMLDivElement>(null);
  const [fit, setFit] = useState(SHELF_LIMIT);
  useLayoutEffect(() => {
    const row = rowRef.current;
    if (!row) return undefined;
    const measure = (): void =>
      setFit(
        Math.max(
          1,
          Math.min(SHELF_LIMIT, Math.floor((row.clientWidth + GAP) / (row.lastElementChild!.clientWidth + GAP)) - 1),
        ),
      );
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(row);
    return () => observer.disconnect();
  }, []);
  const shown = list.slice(0, fit);
  return (
    <section class="cp-home-shelf">
      <div class="cp-head">
        <h2>Library</h2>
        <Button
          variant="ghost"
          size="sm"
          trailing={<Icon name="chevron-right" size={13} />}
          onClick={() => navigate({ name: 'instances' })}
        >
          {total > shown.length + 1 ? `See all ${total}` : 'See all'}
        </Button>
      </div>
      <div class="cp-home-row" ref={rowRef}>
        {shown.map((inst) => {
          const version = `${inst.version_display.loader_label} ${inst.version_display.minecraft_label}`;
          return (
            <button
              key={inst.id}
              type="button"
              class="cp-cover"
              aria-label={`Open ${inst.name}`}
              aria-description={version}
              onClick={() => navigate({ name: 'instance', id: inst.id })}
              onContextMenu={(e) => openInstanceContextMenu(e, inst)}
            >
              <span class="cp-cover-art">
                <InstanceTile inst={inst} />
              </span>
              <strong class="cp-cover-name" title={inst.name}>
                {inst.name}
              </strong>
              <span class="cp-chips" title={version}>
                <InstanceFacts inst={inst} />
              </span>
            </button>
          );
        })}
        <NewInstanceCard />
      </div>
    </section>
  );
}

export function HomeView(): JSX.Element {
  const all = instances.value;
  const username = activeAccount()?.display_name;
  // Home mounts behind onboarding. Only this first visit greets the player as the overlay leaves.
  const firstVisit = useRef(config.value?.onboarding_done === false).current;
  const recent = useMemo(() => recentFirst(all), [all]);
  const lead = recent[0];

  if (!lead) {
    return (
      <div class="cp-view-page cp-home cp-home--empty">
        <Face size={96} />
        {firstVisit && username ? (
          <h1 class="cp-home-welcome">
            <span>Welcome,</span> <span>{username}</span>
          </h1>
        ) : (
          <h1>No instances yet</h1>
        )}
        <div class="cp-home-start">
          <Button size="lg" icon="plus" onClick={openCreate}>
            New instance
          </Button>
          <Button size="lg" variant="secondary" icon="copy" onClick={() => navigate({ name: 'import' })}>
            Bring in from another launcher
          </Button>
        </div>
      </div>
    );
  }
  return (
    <div class="cp-view-page cp-home">
      <Vista inst={lead} />
      <h1 class="cp-home-hello">
        {greetingFor(new Date())}
        {username ? `, ${username}` : ''}
      </h1>
      <Lead inst={lead} />
      <Shelf list={recent.slice(1)} total={all.length} />
    </div>
  );
}
