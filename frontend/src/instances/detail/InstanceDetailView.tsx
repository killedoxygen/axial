import { useNowTicker, whileVisible } from '../../ui/use-now';
import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Button, Chip, Empty, IconButton, Notice, Status, Tabs, type TabItem } from '../../ui/Atoms';
import { Vista } from '../../vista/Vista';
import { openContextMenu } from '../../ui/ContextMenu';
import { contentRevision } from '../../content/activity';
import { instances, selectInstance } from '../state';
import { launchNotices, launchSessions, launchState } from '../../launch/state';
import { navigate, resetViewScroll } from '../../app/route';
import { launchGame, killGame, warmGame } from '../../launch/controller';
import { handleInstallClick } from '../../install/queue';
import { InstallRecovery } from '../../install/DownloadFailureNotice';
import { errMessage } from '../../app/toast';
import { fmtRelative } from '../../ui/format';
import { instanceInstallStatus } from '../../install/status';
import { refreshInstanceReadiness } from '../readiness';
import { resumeInstanceSetup } from '../setup';
import {
  launchActionPresentation,
  launchSessionActivityLabel,
  launchSessionCanStop,
  launchSessionHasLiveProcess,
  launchSessionIsPlaying,
} from '../../launch/presenters';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import { resources as fetchInstanceResources } from '../api';
import { type ResourceLoadState } from './resources';
import { lastListing, readListing } from './listing-cache';
import { LOG_RESOURCE_POLL_MS } from './logs';
import { deleteInstanceFlow, duplicateInstance, openInstanceFolder, renameInstance } from './instance-actions';
import { ModsPane } from './tabs/ModsPane';
import { PacksPane } from './tabs/PacksPane';
import { WorldsPane } from './tabs/WorldsPane';
import { ScreenshotsPane } from './tabs/ScreenshotsPane';
import { LogsPane } from './tabs/LogsPane';
import { SettingsPane } from './tabs/SettingsPane';
import { InstallBarrierPane, LaunchOutcomeNotice, LaunchSplitButton } from './components/launch';
import { PackChips } from './components/pack-origin';
import { cachedModProvenance } from './mod-provenance-cache';

type Tab = 'mods' | 'resourcepacks' | 'shaderpacks' | 'worlds' | 'screenshots' | 'logs' | 'settings';
type TabSelection = { instanceId: string; tab: Tab } | null;

const TABS: TabItem<Tab>[] = [
  { id: 'mods', icon: 'puzzle', label: 'Mods' },
  { id: 'resourcepacks', icon: 'image', label: 'Resource packs' },
  { id: 'shaderpacks', icon: 'palette', label: 'Shaders' },
  { id: 'worlds', icon: 'globe', label: 'Worlds' },
  { id: 'screenshots', icon: 'image', label: 'Screenshots' },
  { id: 'logs', icon: 'terminal', label: 'Logs' },
  { id: 'settings', icon: 'settings', label: 'Settings' },
];

function fmtElapsed(startedAt: string | undefined, now: number): string {
  const start = startedAt ? Date.parse(startedAt) : NaN;
  if (!Number.isFinite(start)) return '0:00';
  const secs = Math.max(0, Math.floor((now - start) / 1000));
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const r = String(secs % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${r}` : `${m}:${r}`;
}

/** How long the game has run. It ticks by itself, so the page around it is not drawn again every second. */
function PlayClock({ since }: { since?: string }): JSX.Element {
  const now = useNowTicker(true);
  return <span class="cp-instance-clock">{fmtElapsed(since, now)}</span>;
}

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
  const resourceRequest = useRef(0);
  const readingResources = useRef(false);
  const session = inst ? launchSessions.value[inst.id] : undefined;
  const sessionActive = Boolean(session);
  const playing = launchSessionIsPlaying(session);
  const processLive = launchSessionHasLiveProcess(session);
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
    if (!quiet) {
      setResources((current) => ({ status: 'loading', data: current.data ?? null }));
      void refreshInstanceReadiness(inst.id, {
        isCurrent: () => request === resourceRequest.current,
        retry: false,
      }).catch(() => {});
    }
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

  const warmId = inst?.launch_action.launchable && !Object.keys(launchSessions.value).length ? inst.id : undefined;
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
    if (!processLive || (currentTab !== 'logs' && currentTab !== 'screenshots' && currentTab !== 'worlds')) return;
    return whileVisible(() => reloadResources(true), LOG_RESOURCE_POLL_MS);
  }, [inst?.id, processLive, currentTab]);

  // Installs, updates and removals change the instance's files whichever tab is open.
  const revision = contentRevision.value;
  const readRevision = useRef(revision);
  useEffect(() => {
    if (readRevision.current === revision) return;
    readRevision.current = revision;
    reloadResources();
  }, [revision]);

  if (!inst) {
    return (
      <div class="cp-view-page">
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
      </div>
    );
  }

  const showModsTab = inst.version_display.supports_mods;
  // Mods and shader loaders both need a mod loader; resource packs work everywhere.
  const modTabs: Tab[] = ['mods', 'shaderpacks'];
  const activeTab: Tab = !showModsTab && modTabs.includes(currentTab) ? 'worlds' : currentTab;
  const visibleTabs = showModsTab ? TABS : TABS.filter((t) => !modTabs.includes(t.id));
  const launchAction = inst.launch_action;
  const installStatus = instanceInstallStatus(inst);
  const installTarget = installStatus.target;
  // Between an install ending and the instance being re-read, its readiness is from before the install: the
  // button keeps working rather than flashing that stale answer.
  const installProgress =
    installStatus.progress ??
    (installStatus.settling && !inst.launch_action.launchable ? { pct: 0, label: 'Finishing up' } : null);
  const installQueued = installStatus.state === 'queued';
  const installQueuedView = installStatus.queuedItem;
  const matchingInstallFailure = installStatus.state === 'failed' ? installStatus.failure : null;
  const installLabel = installStatus.label;
  const installLocked =
    launchAction.primary_action === 'install' && (installStatus.installing || Boolean(matchingInstallFailure));
  const launchPresentation = launchActionPresentation({
    launchAction,
    installQueued,
    installQueuedView,
    installProgress,
    preparing,
  });
  const blocked = launchPresentation.blocked && !sessionActive && !launchPresentation.progress && !installQueued;
  const recovery =
    blocked && launchAction.state_id === 'rosetta_required' ? (
      <InstallRecovery onCheck={() => void refreshInstanceReadiness(inst.id)} />
    ) : installLocked && matchingInstallFailure && !launchPresentation.progress ? (
      <InstallRecovery key={matchingInstallFailure.operationId} failure={matchingInstallFailure} />
    ) : null;
  const status = session ? (
    playing ? (
      <Status tone="accent">
        {sessionLabel} <PlayClock since={session.launchedAt} />
      </Status>
    ) : (
      <Status busy>{sessionLabel}</Status>
    )
  ) : null;

  const onInstall = (): void => {
    if (launchAction.state_id === 'setup_pending') {
      void resumeInstanceSetup(inst.id);
      return;
    }
    if (!installStatus.item) return;
    selectInstance(inst.id);
    handleInstallClick(installStatus.item);
  };
  const onStop = (): void => {
    selectInstance(inst.id);
    void killGame();
  };

  const tabCount = (t: Tab): number | undefined => {
    if (t === 'mods') {
      if (!showModsTab) return undefined;
      const n = resources.data?.mods_count ?? inst.mods_count ?? 0;
      return n > 0 ? n : undefined;
    }
    if (t === 'worlds') {
      const n = resources.data?.worlds_count ?? inst.saves_count ?? 0;
      return n > 0 ? n : undefined;
    }
    if (t === 'screenshots') {
      const n = resources.data?.screenshots_count ?? 0;
      return n > 0 ? n : undefined;
    }
    if (t === 'logs') {
      const n = resources.data?.logs_count ?? 0;
      return n > 0 ? n : undefined;
    }
    return undefined;
  };

  const launchNotice = launchNotices.value[inst.id];
  const packs = cachedModProvenance(inst.id)?.packs ?? [];
  const loader = inst.version_display;

  return (
    <div class="cp-view-page cp-instance" data-running={playing}>
      <Vista inst={inst} />
      <header class="cp-instance-head">
        <h1 class="cp-instance-name" title={inst.name}>
          {inst.name}
        </h1>
        <div class="cp-chips">
          {status}
          <Chip>
            {loader.loader_label}
            {loader.loader_version_label ? ` ${loader.loader_version_label}` : ''}
          </Chip>
          <Chip>{loader.minecraft_label}</Chip>
          {inst.last_played_at && (
            <Chip icon="clock" title={`Last played ${fmtRelative(inst.last_played_at)}`}>
              {fmtRelative(inst.last_played_at)}
            </Chip>
          )}
          <PackChips packs={packs} instanceId={inst.id} />
        </div>
        <div class="cp-instance-actions">
          {sessionActive
            ? canStop && (
                <Button size="lg" variant="secondary" icon="stop" disabled={session?.stopping} onClick={onStop}>
                  Stop
                </Button>
              )
            : (recovery ?? (
                <LaunchSplitButton
                  inst={inst}
                  launchAction={launchAction}
                  installQueued={installQueued}
                  installQueuedView={installQueuedView}
                  installProgress={installProgress}
                  onLaunch={() => void launchGame(inst.id)}
                  onInstall={onInstall}
                  onOpenLogs={() => selectTab('logs')}
                  onOpenSettings={() => selectTab('settings')}
                  preparing={preparing}
                />
              ))}
          <IconButton
            icon="dots"
            size={36}
            tooltip="More"
            onClick={(e) =>
              openContextMenu(e, [
                ...(installLocked
                  ? [{ icon: 'download' as const, label: 'Downloads', onSelect: () => navigate({ name: 'downloads' }) }]
                  : []),
                { icon: 'folder', label: 'Open folder', onSelect: () => void openInstanceFolder(inst.id) },
                {
                  icon: 'folder',
                  label: 'Open resource packs folder',
                  onSelect: () => void openInstanceFolder(inst.id, 'resourcepacks'),
                },
                {
                  icon: 'folder',
                  label: 'Open shader packs folder',
                  onSelect: () => void openInstanceFolder(inst.id, 'shaderpacks'),
                },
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
        </div>
      </header>

      {!installLocked && (
        <Tabs
          tabs={visibleTabs.map((tab) => ({ ...tab, count: tabCount(tab.id) }))}
          active={activeTab}
          onSelect={selectTab}
        />
      )}

      {launchNotice && <LaunchOutcomeNotice inst={inst} notice={launchNotice} />}
      {blocked && launchAction.disabled_reason && (
        <Notice tone={launchAction.tone} title={launchAction.disabled_reason} />
      )}

      {installLocked ? (
        <InstallBarrierPane
          installTarget={installTarget}
          installLabel={installLabel}
          installQueued={installQueued}
          installQueuedView={installQueuedView}
          installProgress={installProgress}
          installFailure={matchingInstallFailure}
        />
      ) : activeTab === 'mods' ? (
        <ModsPane inst={inst} resources={resources} onRefresh={reloadResources} />
      ) : activeTab === 'resourcepacks' || activeTab === 'shaderpacks' ? (
        <PacksPane key={activeTab} inst={inst} folder={activeTab} />
      ) : activeTab === 'worlds' ? (
        <WorldsPane inst={inst} resources={resources} onRefresh={reloadResources} />
      ) : activeTab === 'screenshots' ? (
        <ScreenshotsPane inst={inst} resources={resources} onRefresh={reloadResources} />
      ) : activeTab === 'logs' ? (
        <LogsPane inst={inst} resources={resources} processLive={processLive} onRefresh={reloadResources} />
      ) : (
        <SettingsPane inst={inst} />
      )}
    </div>
  );
}
