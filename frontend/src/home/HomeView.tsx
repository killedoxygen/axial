import type { JSX } from 'preact';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Button, Fact } from '../ui/Atoms';
import { Icon } from '../ui/Icons';
import { InstanceCard, NewInstanceCard, NoInstances } from '../ui/InstanceCard';
import { instanceState } from '../ui/InstanceState';
import { Hero, Page, Section } from '../ui/Page';
import { Vista, warmVistas } from '../vista/Vista';
import { activeAccount } from '../accounts/snapshot';
import { instances } from '../instances/state';
import { fmtRelative } from '../ui/format';
import { recentDestinations } from '../launch/api';
import type { QuickPlay } from '../generated/QuickPlay';
import { launchActionOf } from '../launch/action';
import { launchGame, quickPlay, warmGame } from '../launch/controller';
import { navigate } from '../app/route';
import { config } from '../settings/state';
import { launchSessions, launchState } from '../launch/state';
import { instanceInstallStatus } from '../install/status';
import { joinServer, openInstanceContextMenu } from '../instances/detail/instance-menu';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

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
    <Hero
      name={inst.name}
      facts={
        <>
          <Fact>{inst.version_display.summary_label}</Fact>
          {instanceState(inst) ?? (
            <Fact icon="clock">{inst.last_played_at ? fmtRelative(inst.last_played_at) : 'Not played yet'}</Fact>
          )}
        </>
      }
      onContextMenu={(e) => openInstanceContextMenu(e, inst)}
    >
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
    </Hero>
  );
}

/** One shelf of the other instances' tiles, as many as fit, then the way to add one. */
function Shelf({ list, total }: { list: EnrichedInstance[]; total: number }): JSX.Element {
  const rowRef = useRef<HTMLDivElement>(null);
  const [fit, setFit] = useState(SHELF_LIMIT);
  useLayoutEffect(() => {
    const row = rowRef.current;
    if (!row) return undefined;
    const measure = (): void => {
      const gap = parseFloat(getComputedStyle(row).columnGap);
      const fits = Math.floor((row.clientWidth + gap) / (row.lastElementChild!.clientWidth + gap)) - 1;
      setFit(Math.max(1, Math.min(SHELF_LIMIT, fits)));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(row);
    return () => observer.disconnect();
  }, []);
  const shown = list.slice(0, fit);
  return (
    <Section
      title="Library"
      beside={
        <Button
          variant="ghost"
          size="sm"
          trailing={<Icon name="chevron-right" size={13} />}
          onClick={() => navigate({ name: 'instances' })}
        >
          {total > shown.length + 1 ? `See all ${total}` : 'See all'}
        </Button>
      }
    >
      <div class="cp-home-row" ref={rowRef}>
        {shown.map((inst) => (
          <InstanceCard key={inst.id} inst={inst} onContextMenu={(e) => openInstanceContextMenu(e, inst)} />
        ))}
        <NewInstanceCard />
      </div>
    </Section>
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
      <Page class="cp-home">
        <NoInstances
          title={
            firstVisit && username ? (
              <span class="cp-home-welcome">
                <span>Welcome,</span> <span>{username}</span>
              </span>
            ) : undefined
          }
        />
      </Page>
    );
  }
  return (
    <Page class="cp-home">
      <Vista inst={lead} />
      <p class="cp-home-hello">
        {greetingFor(new Date())}
        {username ? `, ${username}` : ''}
      </p>
      <Lead inst={lead} />
      <Shelf list={recent.slice(1)} total={all.length} />
    </Page>
  );
}
