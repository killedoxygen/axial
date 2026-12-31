import { batch, effect, signal } from '@preact/signals';
import { local, saveLocalState } from '../app/local-state';
import { applyUpdate, checkForUpdate, downloadUpdate } from './api';
import { toast, errMessage } from '../app/toast';
import { hasNativeDesktopRuntime, openExternalURL, requestNativeAppRestart } from '../platform/native';
import { appVersion } from '../app/store';
import { launchSessions, launchState } from '../launch/state';
import { activeDownload, downloadQueue } from '../install/queue';
import { Sound } from '../app/sound';
import type { UpdateFlow } from '../generated/UpdateFlow';
import type { UpdateInfo } from '../generated/UpdateInfo';
import type { UpdateSnapshot } from '../generated/UpdateSnapshot';

const AUTO_CHECK_INTERVAL_MS = 4 * 60 * 60 * 1000;
const AUTO_CHECK_DELAY_MS = 1600;
const AUTO_CHECK_RETRY_MS = 15000;
const AUTO_CHECK_FAILURE_RETRY_DELAYS_MS = [60 * 1000, 5 * 60 * 1000, 15 * 60 * 1000, 60 * 60 * 1000] as const;

export const updateInfo = signal<UpdateInfo | null>(null);
export const updateFlow = signal<UpdateFlow>({
  phase: 'idle',
  version: '',
  received_bytes: 0,
  total_bytes: null,
  percent: null,
  message: '',
  supported: false,
  can_check: false,
  can_download: false,
  can_apply: false,
});
export const updateCheckState = signal<'idle' | 'checking' | 'error'>('idle');
export const updateRestartRequested = signal(false);

/** Set by "Update and restart": the update installs as soon as it is here, but not in the middle of a game. */
const installWhenReady = signal(false);
let autoCheckFailures = 0;
let pendingCheck: Promise<UpdateInfo | null> | null = null;

function displayVersion(version: string): string {
  return version.startsWith('v') ? version : `v${version}`;
}

function updaterSurfaceAvailable(): boolean {
  return hasNativeDesktopRuntime() || __AXIAL_MOCK_API__;
}

export function hasVisibleUpdate(): boolean {
  const info = updateInfo.value;
  return !!(info?.available && local.dismissedUpdateVersion !== info.latest_version);
}

export function updateFlowActive(): boolean {
  return updateFlow.value.phase !== 'idle';
}

export function canInstallUpdateInApp(): boolean {
  return updateInfo.value !== null && updaterSurfaceAvailable();
}

export function dismissAvailableUpdate(): void {
  const info = updateInfo.value;
  if (!info?.available) return;
  local.dismissedUpdateVersion = info.latest_version;
  saveLocalState();
  toast(`Hidden update ${displayVersion(info.latest_version)} for now`);
}

export async function openUpdateAction(): Promise<void> {
  const url = updateInfo.value?.action_url;
  if (!url) return;
  try {
    await openExternalURL(url);
  } catch (err: unknown) {
    toast(`Could not open the release: ${errMessage(err)}`, 'err');
  }
}

export async function openUpdateNotes(): Promise<void> {
  const url = updateInfo.value?.notes_url;
  if (!url) return;
  try {
    await openExternalURL(url);
  } catch (err: unknown) {
    toast(`Could not open the release notes: ${errMessage(err)}`, 'err');
  }
}

export async function openUpdateChecksum(): Promise<void> {
  const url = updateInfo.value?.checksum_url;
  if (!url) return;
  try {
    await openExternalURL(url);
  } catch (err: unknown) {
    toast(`Could not open the checksum: ${errMessage(err)}`, 'err');
  }
}

function isBusy(): boolean {
  return (
    activeDownload.value !== null ||
    downloadQueue.value.view_model.queued_count > 0 ||
    launchState.value.status !== 'idle' ||
    Object.keys(launchSessions.value).length > 0
  );
}

/** Whether the downloaded update installs by itself once downloads and games finish. */
export function updateWaits(): boolean {
  return installWhenReady.value && updateFlow.value.phase === 'ready' && isBusy();
}

export async function restartDesktopApp(): Promise<void> {
  if (!hasNativeDesktopRuntime()) {
    toast('Restart is only available in the desktop app', 'err');
    return;
  }
  try {
    updateRestartRequested.value = true;
    const requested = await requestNativeAppRestart();
    if (!requested) throw new Error('desktop runtime unavailable');
  } catch (err: unknown) {
    updateRestartRequested.value = false;
    toast(`Could not restart: ${errMessage(err)}`, 'err');
  }
}

export function receiveUpdate({ info, flow }: UpdateSnapshot): void {
  const { phase } = updateFlow.value;
  const installs = installWhenReady.value;
  batch(() => {
    updateInfo.value = info;
    updateFlow.value = flow;
  });
  if (flow.phase === phase) return;
  if (flow.phase === 'failed') {
    installWhenReady.value = false;
    if (!hasVisibleUpdate() || Object.keys(launchSessions.value).length > 0) {
      toast(flow.message || 'Update failed', 'err');
    }
  }
  if (flow.phase === 'ready') {
    Sound.ui('done');
    if (!installs) {
      toast(`Update ${displayVersion(flow.version)} downloaded. Restart to install.`);
    } else if (isBusy()) {
      toast(`Update ${displayVersion(flow.version)} ready. It installs once downloads and games finish.`);
    }
  }
  if (flow.phase === 'restart-pending' && (phase === 'ready' || phase === 'applying')) void restartInstalledUpdate();
}

effect(() => {
  if (!installWhenReady.value || updateFlow.value.phase !== 'ready' || isBusy()) return;
  installWhenReady.value = false;
  void applyUpdateAndRestart();
});

async function order(request: Promise<void>): Promise<void> {
  try {
    await request;
  } catch (err: unknown) {
    installWhenReady.value = false;
    // An installation that failed says so itself.
    if (!['applying', 'failed'].includes(updateFlow.value.phase))
      toast(`Update request failed: ${errMessage(err)}`, 'err');
  }
}

export async function startUpdateDownload(): Promise<void> {
  const info = updateInfo.value;
  if (!info?.available) return;
  if (!canInstallUpdateInApp()) await openUpdateAction();
  else await order(downloadUpdate(info.latest_version));
}

export async function downloadAndInstallUpdate(): Promise<void> {
  installWhenReady.value = canInstallUpdateInApp();
  await startUpdateDownload();
}

export async function applyUpdateAndRestart(): Promise<void> {
  await order(applyUpdate());
}

async function restartInstalledUpdate(): Promise<void> {
  if (hasNativeDesktopRuntime()) await restartDesktopApp();
  else toast('Update applied. Restart Axial to finish.');
}

export function checkForUpdates({ silent = false } = {}): Promise<UpdateInfo | null> {
  pendingCheck ??= check(silent).finally(() => {
    pendingCheck = null;
  });
  return pendingCheck;
}

async function check(silent: boolean): Promise<UpdateInfo | null> {
  updateCheckState.value = 'checking';
  try {
    const info = await checkForUpdate();
    updateCheckState.value = 'idle';
    autoCheckFailures = 0;
    if (!silent) {
      if (info.available) toast(`Update ${displayVersion(info.latest_version)} available`, 'info');
      else toast(`You already have ${displayVersion(appVersion.value)}`);
    }
    return info;
  } catch (err: unknown) {
    updateCheckState.value = 'error';
    if (!silent) toast(`Could not check for updates: ${errMessage(err)}`, 'err');
    return null;
  }
}

export function scheduleAutoUpdateCheck(): void {
  if (updaterSurfaceAvailable()) queueAutoUpdateCheck(AUTO_CHECK_DELAY_MS);
}

async function runAutoUpdateCheck(): Promise<void> {
  const { phase, can_check } = updateFlow.value;
  if (phase === 'downloading' || phase === 'applying' || isBusy()) {
    queueAutoUpdateCheck(AUTO_CHECK_RETRY_MS);
  } else if (!can_check || (await checkForUpdates({ silent: true }))) {
    queueAutoUpdateCheck(AUTO_CHECK_INTERVAL_MS);
  } else {
    const last = AUTO_CHECK_FAILURE_RETRY_DELAYS_MS.length - 1;
    queueAutoUpdateCheck(AUTO_CHECK_FAILURE_RETRY_DELAYS_MS[Math.min(autoCheckFailures++, last)]);
  }
}

function queueAutoUpdateCheck(delay: number): void {
  window.setTimeout(() => void runAutoUpdateCheck(), delay);
}
