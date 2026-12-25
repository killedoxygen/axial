import { batch, computed, signal } from '@preact/signals';
import { errMessage, showError, toast } from '../app/toast';
import { dismissFailure, enqueueInstall, removeQueued } from './api';
import { checkedInstalls } from '../instances/state';
import { markContentChanged } from '../content/activity';
import { installQueueRequest } from './item';
import { installQueueNoticePresentation } from './presenters';
import type { InstallAccepted } from '../generated/InstallAccepted';
import type { InstallActionViewModel } from '../generated/InstallActionViewModel';
import type { InstallFailureViewModel } from '../generated/InstallFailureViewModel';
import type { InstallItem } from '../generated/InstallItem';
import type { InstallProgressStepViewModel } from '../generated/InstallProgressStepViewModel';
import type { InstallQueueActiveViewModel } from '../generated/InstallQueueActiveViewModel';
import type { InstallQueueStateResponse } from '../generated/InstallQueueStateResponse';
import type { InstallQueueViewModel } from '../generated/InstallQueueViewModel';
import type { InstallQueuedItemViewModel } from '../generated/InstallQueuedItemViewModel';

export type ActiveDownload = {
  queueId: string;
  installId?: string;
  operationId?: string;
  kind: 'vanilla' | 'loader' | 'content';
  item: InstallItem;
  displayName: string;
  /** Estimated install progress. The measured counts belong to activeStep. */
  pct: number;
  label: string;
  phase: string;
  activeStep: InstallProgressStepViewModel | null;
  startedAt: number | null;
  retryAction?: InstallActionViewModel;
};

export type DownloadFailure = {
  operationId: string;
  item: InstallItem;
  displayName: string;
  /** The instance a content operation targeted, when it was one. */
  instanceId?: string;
  viewModel: InstallFailureViewModel;
  failedAt: number;
};

export type DownloadQueue = {
  items: InstallQueuedItemViewModel[];
  view_model: InstallQueueViewModel;
};

export const emptyDownloadQueue: DownloadQueue = {
  items: [],
  view_model: {
    state_id: 'idle',
    status_label: 'Idle',
    title: 'Nothing downloading',
    summary: 'Launch an instance that needs a download, or install a new Minecraft version, and it will show up here.',
    queued_count: 0,
    queued_count_label: 'No queued downloads',
    queued_item_label: 'No items queued',
    section_title: 'Queue',
    empty_title: 'Nothing downloading',
    empty_summary:
      'Launch an instance that needs a download, or install a new Minecraft version, and it will show up here.',
  },
};

const queueSnapshot = signal<InstallQueueStateResponse | null>(null);
export const activeInstallRetryPending = signal(false);

export function receiveInstalls(next: InstallQueueStateResponse): void {
  const previous = queueSnapshot.value;
  batch(() => {
    updateOverallProgress(next);
    queueSnapshot.value = next;
    // Finished work may have changed the files of any instance.
    if (previous && previous.registry_revision !== next.registry_revision) markContentChanged();
  });
}

export const activeDownload = computed<ActiveDownload | null>(() => {
  const active = queueSnapshot.value?.active;
  return active ? activeDownloadFromQueue(active) : null;
});

/**
 * The queue has moved on (an install finished) and the instances have not been checked since: what they say about
 * being installed or ready is from before, so nothing should present it as an outcome.
 */
export const installedStateSettling = computed<boolean>(() => {
  const snapshot = queueSnapshot.value;
  return snapshot !== null && snapshot.registry_revision !== checkedInstalls.value;
});

export const downloadQueue = computed<DownloadQueue>(() => {
  const snapshot = queueSnapshot.value;
  return snapshot ? { items: snapshot.items, view_model: snapshot.view_model } : emptyDownloadQueue;
});

/** Undismissed failures, newest first. Dismissal is owned by the queue. */
export const downloadFailures = computed<DownloadFailure[]>(() =>
  (queueSnapshot.value?.failures ?? []).map((failure) => ({
    operationId: failure.operation_id,
    item: failure.install_item,
    displayName: failure.label,
    instanceId: failure.install_item.content?.instance_id,
    viewModel: failure.failure_view_model,
    failedAt: failure.failed_at_ms,
  })),
);

// Downloads overlap. Each range estimates how far a step can advance the shared meter.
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

const overall = signal<{ identity: string; pct: number } | null>(null);

function updateOverallProgress(snapshot: InstallQueueStateResponse): void {
  const active = snapshot.active;
  if (!active) {
    overall.value = null;
    return;
  }
  const identity = JSON.stringify([active.queue_id, active.install_id, active.operation_id]);
  const { phase_id: phase, progress_pct: step } = active.progress;
  const previous = overall.peek();
  let pct = previous?.identity === identity && phase !== 'queued' && phase !== 'starting' ? previous.pct : 0;
  const share = STEP_SHARES[phase];
  if (share)
    pct = Math.max(pct, Math.round(share[0] + ((share[1] - share[0]) * Math.max(0, Math.min(100, step))) / 100));
  if (active.progress.terminal && !active.progress.failed) pct = 100;
  overall.value = { identity, pct };
}

function activeDownloadFromQueue(active: InstallQueueActiveViewModel): ActiveDownload {
  return {
    queueId: active.queue_id,
    installId: active.install_id ?? undefined,
    operationId: active.operation_id ?? undefined,
    kind: active.kind,
    item: active.install_item,
    displayName: active.label,
    pct: overall.value?.pct ?? 0,
    label: active.progress.label,
    phase: active.progress.phase_id,
    activeStep: active.progress.active_step ?? null,
    startedAt: active.install_started_at_ms ?? null,
    retryAction: active.retry_action,
  };
}

/** What the queue has to say about a request it accepted. */
export function showInstallNotice(accepted: InstallAccepted): void {
  const notice = installQueueNoticePresentation(accepted.notice);
  if (notice) toast(notice.message, notice.tone, { detail: notice.detail });
}

export function handleInstallClick(item: InstallItem): void {
  void enqueue(item).catch(showInstallQueueError);
}

export function retryFailedInstall(failure: DownloadFailure): void {
  const action = failure.viewModel.retry_action;
  if (action?.action !== 'retry' || action.enabled !== true) return;
  void enqueue(failure.item, { retry: true }).catch(showInstallQueueError);
}

export async function retryActiveInstall(expectedInstallId: string | undefined): Promise<void> {
  const active = activeDownload.value;
  const action = active?.retryAction;
  if (
    !expectedInstallId ||
    active?.installId !== expectedInstallId ||
    activeInstallRetryPending.value ||
    action?.action !== 'retry' ||
    action.enabled !== true
  )
    return;
  activeInstallRetryPending.value = true;
  try {
    await enqueue(active.item, { retry: true, expectedInstallId });
  } catch (error: unknown) {
    showInstallQueueError(error);
  } finally {
    activeInstallRetryPending.value = false;
  }
}

export async function removeQueuedInstall(queueId: string): Promise<void> {
  const item = downloadQueue.value.items.find((candidate) => candidate.queue_id === queueId);
  if (!item || item.remove_action.action !== 'remove_from_queue' || item.remove_action.enabled !== true) return;
  try {
    showInstallNotice(await removeQueued(queueId));
  } catch (error: unknown) {
    showError('Install queue update failed: ' + errMessage(error));
  }
}

/** Dismissal belongs to the queue, so it holds across pages, clients and reloads. */
export async function dismissInstallFailure(failure: DownloadFailure): Promise<void> {
  const action = failure.viewModel.dismiss_action;
  if (action.action !== 'dismiss' || !action.enabled) return;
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
