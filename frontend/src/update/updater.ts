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

/** "Update and restart" was pressed: the player sees the update, and Axial restarts after it. */
const asked = signal(false);
/** Updates come and install by themselves. After one that couldn't, the player gets a button for it. */
const button = signal<'none' | 'offer' | 'retry'>('none');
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

/** What the player sees of it. One that failed unasked is only an update to be had. */
export function updatePhase(): UpdateFlow['phase'] {
  const { phase } = updateFlow.value;
  return phase === 'failed' && button.value !== 'retry' ? 'idle' : phase;
}

export function updateShows(): boolean {
  return asked.value || updateFlow.value.phase === 'restart-pending' || (button.value !== 'none' && hasVisibleUpdate());
}

export function canInstallUpdateInApp(): boolean {
  return updateInfo.value !== null && updaterSurfaceAvailable();
}

export function dismissAvailableUpdate(): void {
  const info = updateInfo.value;
  if (!info?.available) return;
  local.dismissedUpdateVersion = info.latest_version;
  saveLocalState();
  button.value = 'none';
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

function hasGame(): boolean {
  return launchState.value.status !== 'idle' || Object.keys(launchSessions.value).length > 0;
}

function isBusy(): boolean {
  return hasGame() || activeDownload.value !== null || downloadQueue.value.view_model.queued_count > 0;
}

/** Whether the next step comes by itself. */
function goesOn(): boolean {
  const { phase, can_download } = updateFlow.value;
  if (phase === 'ready' || asked.value) return phase === 'ready' || can_download;
  return phase === 'idle' && can_download && button.value === 'none' && hasVisibleUpdate();
}

/** A game has the connection and the disk for itself. Only what was asked for loads beside other downloads. */
function isHeld(): boolean {
  return asked.value && updateFlow.value.phase !== 'ready' ? hasGame() : isBusy();
}

/** Whether it goes on once downloads and games finish. */
export function updateWaits(): boolean {
  return goesOn() && isHeld();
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
  const wasAsked = asked.value;
  batch(() => {
    updateInfo.value = info;
    updateFlow.value = flow;
    if (flow.phase === 'failed' && phase !== 'failed') {
      asked.value = false;
      button.value = wasAsked ? 'retry' : 'offer';
    }
  });
  if (flow.phase === phase || !wasAsked) return;
  // A game hides the button that says it.
  if (flow.phase === 'failed' && hasGame()) toast(flow.message || 'Update failed', 'err');
  if (flow.phase === 'ready') {
    Sound.ui('done');
    if (isBusy()) toast(`Update ${displayVersion(flow.version)} ready. It installs once downloads and games finish.`);
  }
  if (flow.phase === 'restart-pending') {
    asked.value = false;
    void restartDesktopApp();
  }
}

effect(() => {
  if (!goesOn() || isHeld()) return;
  const version = updateInfo.value?.latest_version ?? '';
  void order(updateFlow.value.phase === 'ready' ? applyUpdate() : downloadUpdate(version));
});

async function order(request: Promise<void>): Promise<void> {
  try {
    await request;
  } catch (err: unknown) {
    // An installation that failed says so itself.
    if (!asked.value || ['applying', 'failed'].includes(updateFlow.value.phase)) return;
    batch(() => {
      asked.value = false;
      button.value = 'offer';
    });
    toast(`Update request failed: ${errMessage(err)}`, 'err');
  }
}

export async function updateAndRestart(): Promise<void> {
  if (canInstallUpdateInApp()) asked.value = true;
  else await openUpdateAction();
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
    return;
  }
  if (!can_check || (await checkForUpdates({ silent: true }))) {
    // One that couldn't install gets another chance.
    button.value = 'none';
    queueAutoUpdateCheck(AUTO_CHECK_INTERVAL_MS);
  } else {
    const last = AUTO_CHECK_FAILURE_RETRY_DELAYS_MS.length - 1;
    queueAutoUpdateCheck(AUTO_CHECK_FAILURE_RETRY_DELAYS_MS[Math.min(autoCheckFailures++, last)]);
  }
}

function queueAutoUpdateCheck(delay: number): void {
  window.setTimeout(() => void runAutoUpdateCheck(), delay);
}
