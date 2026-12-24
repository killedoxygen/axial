import { h } from 'preact';
import { computed } from '@preact/signals';
import { launchSessions, launchState } from '../launch/state';
import { restDuringGameplay, whileVisible } from '../ui/use-now';
import { activeDownload, installedStateSettling } from '../install/queue';
import { instances } from '../instances/state';
import { refreshInstanceReadiness } from '../instances/readiness';
import type { ComponentChildren, ComponentType, JSX } from 'preact';
import { useEffect, useErrorBoundary, useLayoutEffect, useState } from 'preact/hooks';
import { AppFrame } from './shell/AppFrame';
import { BootSplash } from './shell/BootSplash';
import { HomeView } from '../home/HomeView';
import { Button, Empty } from '../ui/Atoms';
import { DialogHost } from '../ui/Dialog';
import { ContextMenuHost } from '../ui/ContextMenu';
import { TipHost } from '../ui/Tip';
import { ToastHost } from '../ui/ToastHost';
import {
  accountSwitcherOpen,
  commandPaletteOpen,
  createOpen,
  prepareViewScroll,
  restoreViewScroll,
  route,
  routeScrollKey,
  showOnboardingOverlay,
} from './route';
import { bootstrapState, devMode } from './store';
import { useLeave } from '../ui/use-leave';
import { useShortcuts } from './use-shortcuts';
import { leaveView } from '../ui/motion';
import { reportRenderError } from './error-reporting';
import { reloadApplication } from './preferences/persistence';

type DevLabViewComponent = (typeof import('../dev-lab/DevLabView'))['DevLabView'];

const deferredViewPreloads: (() => Promise<void>)[] = [];

/** Limit speculative imports to one per idle slice. Navigation can always load a skipped view. */
export function preloadDeferredViews(): void {
  let index = 0;
  const next = (): void => {
    if (document.hidden || launchState.value.status === 'preparing' || Object.keys(launchSessions.value).length) return;
    const preload = deferredViewPreloads[index++];
    if (preload) void preload().then(schedule, schedule);
  };
  const schedule = (): void => {
    if (index >= deferredViewPreloads.length) return;
    if (typeof window.requestIdleCallback === 'function') window.requestIdleCallback(next, { timeout: 3000 });
    else window.setTimeout(next, index ? 50 : 400);
  };
  schedule();
}

const InstanceDetailRoute = createRouteLoader<{ id: string }>(
  async () => (await import('../instances/detail/InstanceDetailView')).InstanceDetailView,
);

const InstancesRoute = createRouteLoader(async () => (await import('../instances/InstancesView')).InstancesView);

const DiscoverRoute = createPageRouteLoader(async () => (await import('../discover/DiscoverView')).DiscoverView);
const ContentDetailRoute = createRouteLoader(
  async () => (await import('../discover/ContentDetailView')).ContentDetailView,
);

const CreateOverlay = createRouteLoader(async () => (await import('../create/CreateView')).CreateView);
const CommandPaletteOverlay = createOverlayLoader(async () => (await import('../ui/CommandPalette')).CommandPalette);
const AccountSwitcherOverlay = createOverlayLoader(
  async () => (await import('../accounts/AccountSwitcher')).AccountSwitcher,
);

const AccountsRoute = createRouteLoader(async () => (await import('../accounts/AccountsView')).AccountsView);

const SettingsRoute = createRouteLoader(async () => (await import('../settings/SettingsView')).SettingsView);

const ImportRoute = createRouteLoader(async () => (await import('../import/ImportView')).ImportView);

const DownloadsRoute = createPageRouteLoader(async () => (await import('../install/DownloadsView')).DownloadsView);

const OnboardingOverlay = createRouteLoader(async () => (await import('../onboarding/Onboarding')).Onboarding);

const loadDevLabView = __AXIAL_ENABLE_DEV_LAB__
  ? async (): Promise<DevLabViewComponent> => (await import('../dev-lab/DevLabView')).DevLabView
  : null;

const DevLabRouteView = loadDevLabView ? createRouteLoader(loadDevLabView) : null;

function createPageRouteLoader<P extends object>(load: () => Promise<ComponentType<P>>): ComponentType<P> {
  return createRouteLoader(load, { restoresViewScroll: true });
}

/** An overlay shows nothing until its code arrives; a route says it is loading. */
function createOverlayLoader<P extends object>(load: () => Promise<ComponentType<P>>): ComponentType<P> {
  return createRouteLoader(load, { silent: true });
}

function createRouteLoader<P extends object>(
  load: () => Promise<ComponentType<P>>,
  { restoresViewScroll = false, silent = false } = {},
): ComponentType<P> {
  let loadedView: ComponentType<P> | null = null;

  deferredViewPreloads.push(async () => {
    loadedView ??= await load();
  });

  return function LazyRouteView(props: P): JSX.Element | null {
    const [View, setView] = useState<ComponentType<P> | null>(() => loadedView);
    const [failed, setFailed] = useState(false);

    useEffect(() => {
      if (View) return;
      let mounted = true;
      setFailed(false);
      void load()
        .then((view) => {
          loadedView = view;
          if (mounted) setView(() => view);
        })
        .catch(() => {
          if (mounted) setFailed(true);
        });
      return () => {
        mounted = false;
      };
    }, [View]);

    if (!View) return silent ? null : <RouteLoadingFallback failed={failed} />;
    const content = h(View, props);
    return restoresViewScroll ? <RouteScrollReady>{content}</RouteScrollReady> : content;
  };
}

function RouteScrollReady({ children }: { children: ComponentChildren }): JSX.Element {
  const key = routeScrollKey(route.value);
  useLayoutEffect(() => restoreViewScroll(key), [key]);
  return <>{children}</>;
}

function RouteLoadingFallback({ failed = false }: { failed?: boolean }): JSX.Element {
  return (
    <div
      role="status"
      aria-live="polite"
      style={{
        minHeight: 'min(420px, 64vh)',
        display: 'grid',
        placeItems: 'center',
        color: 'var(--text-dim)',
        fontSize: 13,
      }}
    >
      {failed ? 'Could not load view.' : 'Loading view...'}
    </div>
  );
}

function DevLabRoute(): JSX.Element {
  if (!DevLabRouteView || !devMode.value) return <SettingsRoute />;
  return <DevLabRouteView />;
}

function CurrentView(): JSX.Element {
  const r = route.value;
  const routeKey = routeScrollKey(r);
  useLayoutEffect(() => {
    prepareViewScroll(routeKey);
  }, [routeKey]);
  switch (r.name) {
    case 'home':
      return (
        <RouteScrollReady>
          <HomeView />
        </RouteScrollReady>
      );
    case 'instances':
      return <InstancesRoute />;
    case 'instance':
      return <InstanceDetailRoute id={r.id} />;
    case 'discover':
      return <DiscoverRoute />;
    case 'content':
      return <ContentDetailRoute />;
    case 'dev-lab':
      return <DevLabRoute />;
    case 'import':
      return <ImportRoute />;
    case 'downloads':
      return <DownloadsRoute />;
    case 'accounts':
      return <AccountsRoute />;
    case 'settings':
      return <SettingsRoute />;
  }
}

/** One place's page. Going to another place, it leaves over the view while the next arrives. */
function RoutePage(): JSX.Element {
  const leaving = useLeave<HTMLDivElement>(leaveView);
  return (
    <div class="cp-route" ref={leaving}>
      <CurrentView />
    </div>
  );
}

function AppErrorBoundary({ children }: { children: ComponentChildren }): JSX.Element {
  const [reloadFailed, setReloadFailed] = useState(false);
  const [error] = useErrorBoundary((caughtError) => {
    reportRenderError(caughtError);
  });

  if (error) {
    const reload = (): void => {
      void (async () => {
        try {
          setReloadFailed(!(await reloadApplication()));
        } catch {
          setReloadFailed(true);
        }
      })();
    };
    return (
      <div class="cp-crash">
        <Empty
          tone="err"
          title="Axial hit a render error"
          actions={
            <Button variant="secondary" icon="refresh" onClick={reload}>
              Reload
            </Button>
          }
        >
          {reloadFailed
            ? 'Interface preferences could not be confirmed. Keep this window open and retry Reload.'
            : 'Reloading usually gets the launcher back in sync with the backend.'}
        </Empty>
      </div>
    );
  }

  return <>{children}</>;
}

const playing = computed(() => Object.values(launchSessions.value).some((session) => session.viewModel.playing));

/** An instance waits for something that nothing here announces, such as a game left over from an earlier run. */
const waiting = computed(
  () =>
    !activeDownload.value &&
    !installedStateSettling.value &&
    instances.value.some((inst) => inst.launch_action.state_id === 'busy' && !launchSessions.value[inst.id]),
);

function AppContent(): JSX.Element {
  useShortcuts();
  const active = playing.value;
  useEffect(() => (active ? restDuringGameplay() : undefined), [active]);
  const recheck = waiting.value;
  useEffect(() => {
    if (!recheck) return;
    return whileVisible(() => void refreshInstanceReadiness(undefined, { retry: false }).catch(() => {}), 5000);
  }, [recheck]);
  return (
    <>
      {bootstrapState.value === 'ready' && (
        <AppFrame>
          <RoutePage key={route.value.name} />
        </AppFrame>
      )}
      {createOpen.value && <CreateOverlay />}
      {accountSwitcherOpen.value && <AccountSwitcherOverlay />}
      {showOnboardingOverlay.value && <OnboardingOverlay />}
      <DialogHost />
      <ContextMenuHost />
      <ToastHost />
      <TipHost />
      {commandPaletteOpen.value && <CommandPaletteOverlay />}
      <BootSplash />
    </>
  );
}

export function App(): JSX.Element {
  return (
    <AppErrorBoundary>
      <AppContent />
    </AppErrorBoundary>
  );
}
