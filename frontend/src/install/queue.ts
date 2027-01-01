import { batch, computed, signal, type ReadonlySignal } from '@preact/signals';
import { Sound } from '../app/sound';
import { firstTime } from '../app/habits';
import { errMessage, showError, toast } from '../app/toast';
import { dismissFailure, enqueueInstall, removeQueued } from './api';
import { checkedInstalls } from '../instances/state';
import { markContentChanged } from '../content/activity';
import { desktopPlatform } from '../platform/native';
import { installQueueRequest } from './item';
import { installQueueNoticePresentation } from './presenters';
import type { InstallAccepted } from '../generated/InstallAccepted';
import type { InstallFailureViewModel } from '../generated/InstallFailureViewModel';
import type { InstallItem } from '../generated/InstallItem';
import type { InstallQueueStateResponse } from '../generated/InstallQueueStateResponse';
import type { InstallQueuedItemViewModel } from '../generated/InstallQueuedItemViewModel';

export type ActiveDownload = {
  kind: 'vanilla' | 'loader' | 'content';
  item: InstallItem;
  displayName: string;
  startedAt: number | null;
};

export type DownloadFailure = {
  operationId: string;
  item: InstallItem;
  displayName: string;
  viewModel: InstallFailureViewModel;
  failedAt: number;
};

const queueSnapshot = signal<InstallQueueStateResponse | null>(null);

export function receiveInstalls(next: InstallQueueStateResponse): void {
  const previous = queueSnapshot.value;
  batch(() => {
    updateProgress(next);
    queueSnapshot.value = next;
    // Finished work may have changed the files of any instance.
    if (previous && previous.registry_revision !== next.registry_revision) markContentChanged();
  });
  if (next.active && next.active.kind !== 'content') explainFirewall();
  const ran = previous?.active?.operation_id;
  if (!ran || next.active?.operation_id === ran) return;
  if (next.failures?.some((failure) => failure.operation_id === ran)) Sound.ui('wrong');
  else if (!next.active && next.items.length === 0) Sound.ui('done');
}

/** Comes with the first game, because Windows asks over the running game, where Axial can't say anything. */
function explainFirewall(): void {
  if (desktopPlatform() !== 'windows' || !firstTime('tip.windows-firewall')) return;
  toast('Windows will ask about Java', 'info', {
    detail:
      'When you open Multiplayer, Windows asks about “OpenJDK” or “Zulu”, the Java that runs Minecraft. Choose Allow to play with people on your home network.',
    duration: Infinity,
  });
}

/** Stays the same object until it says something else, so that progress alone draws no list or page again. */
function steady<T>(read: () => T): ReadonlySignal<T> {
  let last!: T;
  return computed(() => {
    const next = read();
    if (JSON.stringify(next) !== JSON.stringify(last)) last = next;
    return last;
  });
}

export const activeDownload = steady<ActiveDownload | null>(() => {
  const active = queueSnapshot.value?.active;
  return active
    ? {
        kind: active.kind,
        item: active.install_item,
        displayName: active.label,
        startedAt: active.install_started_at_ms ?? null,
      }
    : null;
});

/**
 * An install has finished but the instances were not read again yet, so what they say about being
 * ready is old.
 */
export const installedStateSettling = computed<boolean>(() => {
  const snapshot = queueSnapshot.value;
  return snapshot !== null && snapshot.registry_revision !== checkedInstalls.value;
});

export const downloadQueue = steady<InstallQueuedItemViewModel[]>(() => queueSnapshot.value?.items ?? []);

/** Newest first. */
export const downloadFailures = steady<DownloadFailure[]>(() =>
  (queueSnapshot.value?.failures ?? []).map((failure) => ({
    operationId: failure.operation_id,
    item: failure.install_item,
    displayName: failure.label,
    viewModel: failure.failure_view_model,
    failedAt: failure.failed_at_ms,
  })),
);

// Downloads overlap, so these shares of the meter are estimates.
const STEP_SHARES: Record<string, [from: number, to: number]> = {
  version_json: [0, 3],
  client_jar: [3, 12],
  libraries: [12, 35],
  assets: [35, 80],
  java_runtime: [3, 20],
  game_publish: [80, 90],
  loader_publish: [98, 99],
  processors: [90, 98],
  content_planning: [0, 10],
  content_download: [10, 92],
  content_commit: [92, 99],
};

/** How far the active download is, estimated. Changes many times a second: only what shows it reads it. */
export const installProgress = signal<{ identity: string; pct: number; label: string } | null>(null);

function updateProgress(snapshot: InstallQueueStateResponse): void {
  const active = snapshot.active;
  if (!active) {
    installProgress.value = null;
    return;
  }
  const identity = active.operation_id;
  const { phase_id: phase, progress_pct: step, label } = active.progress;
  const previous = installProgress.peek();
  let pct = previous?.identity === identity && phase !== 'queued' && phase !== 'starting' ? previous.pct : 0;
  const share = STEP_SHARES[phase];
  if (share)
    pct = Math.max(pct, Math.round(share[0] + ((share[1] - share[0]) * Math.max(0, Math.min(100, step))) / 100));
  installProgress.value = { identity, pct, label };
}

export function showInstallNotice(accepted: InstallAccepted): void {
  const notice = installQueueNoticePresentation(accepted.notice);
  if (notice) toast(notice.message, notice.tone, { detail: notice.detail });
}

export function handleInstallClick(item: InstallItem): void {
  void enqueue(item).catch(showInstallQueueError);
}

export function retryFailedInstall(failure: DownloadFailure): void {
  void enqueue(failure.item, { retry: true }).catch(showInstallQueueError);
}

export async function removeQueuedInstall(queueId: string): Promise<void> {
  if (!downloadQueue.value.some((item) => item.queue_id === queueId)) return;
  try {
    showInstallNotice(await removeQueued(queueId));
  } catch (error: unknown) {
    showError('Install queue update failed: ' + errMessage(error));
  }
}

/** The queue remembers it, so it also holds after a reload. */
export async function dismissInstallFailure(failure: DownloadFailure): Promise<void> {
  try {
    await dismissFailure(failure.operationId);
  } catch (error: unknown) {
    showError('Could not dismiss the failure: ' + errMessage(error));
  }
}

async function enqueue(item: InstallItem, options: Parameters<typeof enqueueInstall>[1] = {}): Promise<void> {
  showInstallNotice(await enqueueInstall(installQueueRequest(item), options));
}

function showInstallQueueError(error: unknown): void {
  showError('Install queue failed: ' + errMessage(error));
}
