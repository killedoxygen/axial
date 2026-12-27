import { initializeApiBase, isApiError } from '../platform/transport';
import { preloadDeferredViews } from './App';
import { applicationStatus, getConfig, systemResources } from '../settings/api';
import { musicStatus } from '../music/api';
import { refreshAccountsData } from '../accounts/state';
import { Music } from '../music/music';
import { followChanges } from './live';
import { loadLocalState, local } from './local-state';
import { Sound, bindButtonSounds } from './sound';
import { appVersion, bootstrapError, bootstrapState, devMode, offers } from './store';
import { config, systemInfo } from '../settings/state';
import { applyTheme } from './theme';
import { errMessage, toast } from './toast';
import { route, showOnboardingOverlay } from './route';
import { scheduleAutoUpdateCheck } from '../update/updater';
import { warmHome } from '../home/HomeView';

/** How long the first state may take before the player hears about it. A slow, busy computer needs a while. */
const STATE_PATIENCE_MS = 40_000;

let apiInitialized = false;
let activeAttempt: Promise<void> | null = null;
let interfaceReady = false;

export function startApplicationBootstrap(): Promise<void> {
  if (activeAttempt) return activeAttempt;

  bootstrapError.value = null;
  bootstrapState.value = 'loading';
  activeAttempt = runApplicationBootstrap()
    .catch((error: unknown) => {
      bootstrapError.value = { connected: isApiError(error), message: errMessage(error) };
      bootstrapState.value = 'error';
    })
    .finally(() => {
      activeAttempt = null;
    });
  return activeAttempt;
}

async function launcherState(): Promise<void> {
  let timer: number | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = window.setTimeout(
      () => reject(new Error('The launcher could not load its initial state.')),
      STATE_PATIENCE_MS,
    );
  });
  await Promise.race([followChanges(), late]).finally(() => window.clearTimeout(timer));
}

async function runApplicationBootstrap(): Promise<void> {
  if (!apiInitialized) {
    await initializeApiBase();
    apiInitialized = true;
  }

  const [configRes, statusRes, systemRes, musicStatusRes] = await Promise.all([
    getConfig(),
    applicationStatus(),
    systemResources().catch(() => null),
    musicStatus().catch(() => null),
    loadLocalState(),
  ]);
  appVersion.value = statusRes.version;
  offers.value = statusRes;

  config.value = configRes;
  if (!interfaceReady) {
    route.value = local.route;
    applyTheme(local.theme, local.customHue, {
      silent: true,
      vibrancy: local.customVibrancy,
      lightness: local.lightness,
    });
    Sound.enabled = local.sounds;
    void Sound.warmup();
    bindButtonSounds();
    interfaceReady = true;
  }
  systemInfo.value = systemRes;
  devMode.value = statusRes.dev_mode;
  Music.setFileCount(musicStatusRes?.count);

  // Who is playing is known before the first frame, wherever the launcher opens; it never rejects.
  await Promise.all([launcherState(), refreshAccountsData()]);

  // Home's picture belongs to its first frame.
  if (route.value.name === 'home') await warmHome();

  Music.applyConfig(configRes);
  bootstrapState.value = 'ready';
  preloadDeferredViews();

  // Lost records are named only once, at this start.
  for (const warning of statusRes.warnings) toast(warning, 'warn', { duration: 60_000 });

  if (configRes.onboarding_done === false) {
    showOnboardingOverlay.value = true;
  } else if (Music.enabled) {
    const startMusic = (): void => {
      void Music.play();
    };
    window.addEventListener('pointerdown', startMusic, { once: true, capture: true });
    window.addEventListener('keydown', startMusic, { once: true, capture: true });
  }

  scheduleAutoUpdateCheck();
}
