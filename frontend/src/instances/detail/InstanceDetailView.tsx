import { whileVisible } from '../../ui/use-now';
import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Button, Chip, Empty, IconButton, Status, Tabs, type TabItem } from '../../ui/Atoms';
import { VersionChips } from '../../ui/InstanceState';
import { Hero, Page } from '../../ui/Page';
import { Vista } from '../../vista/Vista';
import { openContextMenu } from '../../ui/ContextMenu';
import { contentRevision } from '../../content/activity';
import { instances } from '../state';
import { installInstance } from '../action';
import { launchNotices, launchSessions, launchState } from '../../launch/state';
import { navigate, resetViewScroll } from '../../app/route';
import { launchActionOf } from '../../launch/action';
import { launchGame, killGame, warmGame } from '../../launch/controller';
import { PlayClock } from '../../launch/PlayClock';
import { RetryInstall } from '../../install/DownloadFailureNotice';
import { errMessage } from '../../app/toast';
import { fmtRelative } from '../../ui/format';
import { instanceInstallStatus } from '../../install/status';
import {
  launchSessionActivityLabel,
  launchSessionCanStop,
  launchSessionHasLiveProcess,
  launchSessionIsPlaying,
} from '../../launch/presenters';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import { packs, resources as fetchInstanceResources, worlds as listWorlds } from '../api';
import { type ResourceLoadState } from './resources';
import { lastListing, readListing } from './listing-cache';
import { useListing } from './listings';
import { LOG_RESOURCE_POLL_MS } from './logs';
import { deleteInstanceFlow, duplicateInstance, openInstanceFolder, renameInstance } from './instance-actions';
import { ModsPane } from './tabs/ModsPane';
import { PacksPane } from './tabs/PacksPane';
import { WorldsPane } from './tabs/WorldsPane';
import { ScreenshotsPane } from './tabs/ScreenshotsPane';
import { LogsPane } from './tabs/LogsPane';
import { SettingsPane } from './tabs/SettingsPane';
import { FaultNotice } from './components/fault';
import { InstallBarrierPane, LaunchButton, LaunchOutcomeNotice } from './components/launch';
import { faultOf, isCrash } from '../../activity/state';
import { PackFacts } from './components/pack-origin';
import { cachedModProvenance } from './mod-provenance-cache';

type Tab = 'mods' | 'resourcepacks' | 'shaderpacks' | 'worlds' | 'screenshots' | 'logs' | 'settings';
type TabSelection = { instanceId: string; tab: Tab } | null;

const TABS: TabItem<Tab>[] = [
  { id: 'mods', icon: 'puzzle', label: 'Mods' },
  { id: 'resourcepacks', icon: 'image', label: 'Resource packs' },
  { id: 'shaderpacks', icon: 'palette', label: 'Shaders' },
  { id: 'worlds', icon: 'globe', label: 'Worlds' },
  { id: 'screenshots', icon: 'camera', label: 'Screenshots' },
  { id: 'logs', icon: 'terminal', label: 'Logs' },
  { id: 'settings', icon: 'settings', label: 'Settings' },
];

function defaultTabFor(inst: EnrichedInstance | undefined): Tab {
  return inst?.version_display.supports_mods ? 'mods' : 'worlds';
}

export function InstanceDetailView({ id }: { id: string }): JSX.Element {
  return <InstanceDetailContent key={id} id={id} />;
}

function InstanceDetailContent({ id }: { id: string }): JSX.Element {
  const inst = instances.value.find((i) => i.id === id);
  const [selectedTab, setSelectedTab] = useState<TabSelection>(null);
  const selectedTabForCurrentInstance = selectedTab?.instanceId === id ? selectedTab.tab : null;
  const [resources, setResources] = useState<ResourceLoadState>(() => ({
    status: 'loading',
    data: lastListing(id, 'resources'),
  }));
  const resourcePacks = useListing(id, 'resourcepacks', () => packs(id, 'resourcepacks'));
  const shaderPacks = useListing(id, 'shaderpacks', () => packs(id, 'shaderpacks'));
  const resourceRequest = useRef(0);
  const readingResources = useRef(false);
  const session = inst ? launchSessions.value[inst.id] : undefined;
  const sessionActive = Boolean(session);
  const playing = launchSessionIsPlaying(session);
  const processLive = launchSessionHasLiveProcess(session);
  // Not with the other resources: measuring large worlds takes a while, and only their own list needs it.
  const worlds = useListing(id, 'worlds', () => listWorlds(id), `${processLive} ${inst?.launch_action.state_id}`);
  const lastWorlds = useRef(worlds);
  lastWorlds.current = worlds;
  const canStop = launchSessionCanStop(session);
  const sessionLabel = launchSessionActivityLabel(session);
  const launch = launchState.value;
  const preparing = inst && launch.status === 'preparing' && launch.instanceId === inst.id ? launch : null;
  const selectTab = (next: Tab): void => {
    setSelectedTab({ instanceId: id, tab: next });
    resetViewScroll();
  };

  const reloadResources = (quiet = false): void => {
    if (!inst || (quiet && readingResources.current)) return;
    readingResources.current = true;
    const request = ++resourceRequest.current;
    if (!quiet) setResources((current) => ({ status: 'loading', data: current.data ?? null }));
    const keep = readListing(inst.id, 'resources');
    void fetchInstanceResources(inst.id)
      .then((data) => {
        keep(data);
        if (request === resourceRequest.current) setResources({ status: 'ready', data });
      })
      .catch((err) => {
        if (request !== resourceRequest.current) return;
        setResources((current) => ({
          status: 'error',
          data: current.data ?? null,
          error: errMessage(err),
        }));
      })
      .finally(() => {
        if (request === resourceRequest.current) readingResources.current = false;
      });
  };

  const warmId =
    inst && launchActionOf(inst).primary_action === 'launch' && !Object.keys(launchSessions.value).length
      ? inst.id
      : undefined;
  useEffect(() => warmGame(warmId), [warmId, inst?.version_id, inst?.revision]);

  // Setup and install hold the instance directory, so reread once the launch state settles.
  useEffect(() => {
    if (!inst) return;
    reloadResources();
    return () => {
      resourceRequest.current += 1;
    };
  }, [inst?.id, processLive, inst?.launch_action.state_id]);

  const currentTab = selectedTabForCurrentInstance ?? defaultTabFor(inst);
  useEffect(() => {
    if (!processLive) return;
    if (currentTab === 'worlds') {
      const reload = (): void => {
        if (lastWorlds.current.status !== 'loading') lastWorlds.current.refresh();
      };
      return whileVisible(reload, LOG_RESOURCE_POLL_MS);
    }
    if (currentTab === 'logs' || currentTab === 'screenshots')
      return whileVisible(() => reloadResources(true), LOG_RESOURCE_POLL_MS);
  }, [inst?.id, processLive, currentTab]);

  const revision = contentRevision.value;
  const readRevision = useRef(revision);
  useEffect(() => {
    if (readRevision.current === revision) return;
    readRevision.current = revision;
    reloadResources();
  }, [revision]);

  if (!inst) {
    return (
      <Page>
        <Empty
          title="Instance not found"
          actions={
            <Button variant="secondary" icon="chevron-left" onClick={() => navigate({ name: 'instances' })}>
              Back to instances
            </Button>
          }
        >
          That instance might have been deleted.
        </Empty>
      </Page>
    );
  }

  const showModsTab = inst.version_display.supports_mods;
  // Mods and shader loaders both need a mod loader; resource packs work everywhere.
  const modTabs: Tab[] = ['mods', 'shaderpacks'];
  const activeTab: Tab = !showModsTab && modTabs.includes(currentTab) ? 'worlds' : currentTab;
  const visibleTabs = showModsTab ? TABS : TABS.filter((t) => !modTabs.includes(t.id));
  const launchAction = launchActionOf(inst);
  const installStatus = instanceInstallStatus(inst);
  const installTarget = installStatus.target;
  // After an install the instance has to be read again. Until then the button keeps working,
  // because what it knows is old.
  const installProgress =
    installStatus.progress ??
    (installStatus.settling && launchAction.primary_action === 'install' ? { pct: 0, label: 'Finishing up' } : null);
  const installQueued = installStatus.state === 'queued';
  const matchingInstallFailure = installStatus.state === 'failed' ? installStatus.failure : null;
  const installLabel = installStatus.label;
  const installLocked =
    launchAction.primary_action === 'install' && (installStatus.installing || Boolean(matchingInstallFailure));
  const recovery =
    installLocked && matchingInstallFailure && !preparing ? <RetryInstall failure={matchingInstallFailure} /> : null;
  const fault = faultOf(inst.id);
  const launchNotice = launchNotices.value[inst.id];
  const crashed = !session && fault !== undefined && isCrash(fault);
  const status = session ? (
    playing ? (
      <Status tone="accent">
        {sessionLabel} <PlayClock since={session.launched_at} />
      </Status>
    ) : (
      <Status busy>{sessionLabel}</Status>
    )
  ) : null;

  const counts: Partial<Record<Tab, number>> = {
    mods: resources.data?.mods.length,
    resourcepacks: resourcePacks.data?.length,
    shaderpacks: shaderPacks.data?.length,
    worlds: worlds.data?.length,
    screenshots: resources.data?.screenshots.length,
    logs: resources.data?.logs.length,
  };

  const loader = inst.version_display;

  return (
    <Page class="cp-instance" data-running={playing} data-crashed={crashed}>
      <Vista inst={inst} />
      <Hero
        name={inst.name}
        facts={
          <>
            {status}
            <VersionChips
              loader={loader.supports_mods ? loader.loader_detail_label : loader.loader_label}
              minecraft={loader.minecraft_label}
            />
            {!session && inst.last_played_at && (
              <Chip icon="clock" title={`Last played ${fmtRelative(inst.last_played_at)}`}>
                {fmtRelative(inst.last_played_at)}
              </Chip>
            )}
            <PackFacts packs={cachedModProvenance(inst.id)?.packs ?? []} instanceId={inst.id} />
          </>
        }
      >
        {sessionActive
          ? canStop && (
              <Button
                variant="secondary"
                icon="stop"
                disabled={session?.phase === 'stopping'}
                onClick={() => void killGame(inst.id)}
              >
                Stop
              </Button>
            )
          : (recovery ?? (
              <LaunchButton
                // Axial refuses to start a dangerous mod, so starting is not the step to take.
                quiet={fault?.state.kind === 'dangerous'}
                launchAction={launchAction}
                installQueued={installQueued}
                installing={installProgress !== null}
                onLaunch={() => void launchGame(inst.id)}
                onInstall={() => installInstance(inst)}
                preparing={preparing}
              />
            ))}
        <IconButton
          icon="dots"
          tooltip="More"
          onClick={(e) =>
            openContextMenu(e, [
              ...(installLocked
                ? [{ icon: 'download' as const, label: 'Downloads', onSelect: () => navigate({ name: 'downloads' }) }]
                : []),
              { icon: 'folder', label: 'Open folder', onSelect: () => void openInstanceFolder(inst.id) },
              { icon: 'copy', label: 'Duplicate', onSelect: () => void duplicateInstance(inst) },
              { icon: 'edit', label: 'Rename', onSelect: () => void renameInstance(inst) },
              { label: '', onSelect: () => {}, divider: true },
              {
                icon: 'trash',
                label: 'Delete',
                onSelect: () => void deleteInstanceFlow(inst, () => navigate({ name: 'instances' })),
                danger: true,
              },
            ])
          }
        />
      </Hero>

      {!installLocked && (
        <Tabs
          tabs={visibleTabs.map((tab) => ({ ...tab, count: counts[tab.id] || undefined }))}
          active={activeTab}
          onSelect={selectTab}
        />
      )}

      {fault ? (
        <FaultNotice inst={inst} fault={fault} onOpenSettings={() => selectTab('settings')} />
      ) : (
        launchNotice && <LaunchOutcomeNotice inst={inst} notice={launchNotice} />
      )}

      {installLocked ? (
        <InstallBarrierPane
          installTarget={installTarget}
          installLabel={installLabel}
          installQueued={installQueued}
          installProgress={installProgress}
          installFailure={matchingInstallFailure}
        />
      ) : activeTab === 'mods' ? (
        <ModsPane inst={inst} resources={resources} onRefresh={reloadResources} />
      ) : activeTab === 'resourcepacks' || activeTab === 'shaderpacks' ? (
        <PacksPane
          key={activeTab}
          inst={inst}
          folder={activeTab}
          listing={activeTab === 'resourcepacks' ? resourcePacks : shaderPacks}
        />
      ) : activeTab === 'worlds' ? (
        <WorldsPane inst={inst} listing={worlds} />
      ) : activeTab === 'screenshots' ? (
        <ScreenshotsPane inst={inst} resources={resources} onRefresh={reloadResources} />
      ) : activeTab === 'logs' ? (
        <LogsPane inst={inst} resources={resources} processLive={processLive} onRefresh={reloadResources} />
      ) : (
        <SettingsPane inst={inst} />
      )}
    </Page>
  );
}
