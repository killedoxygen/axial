import type { SessionSnapshot } from '../generated/SessionSnapshot';
import type { LaunchAction } from './action';
import type { LaunchState } from './state';
import type { IconName } from '../ui/Icons';

type LaunchSessionPresentationInput = Pick<SessionSnapshot, 'view_model'>;

export function launchSessionIsPlaying(session: LaunchSessionPresentationInput | undefined): boolean {
  return session?.view_model.playing === true;
}

export function launchSessionCanStop(session: LaunchSessionPresentationInput | undefined): boolean {
  return session?.view_model.can_stop === true;
}

export function launchSessionHasLiveProcess(session: LaunchSessionPresentationInput | undefined): boolean {
  return session?.view_model.process_live === true;
}

export function launchSessionActivityLabel(session: LaunchSessionPresentationInput | undefined): string {
  const backendLabel = session?.view_model.label.trim();
  if (backendLabel) return backendLabel;
  return 'Preparing launch';
}

interface LaunchActionPresentationInput {
  launchAction: LaunchAction;
  installQueued: boolean;
  installQueuedView?: { title: string; summary: string };
  installProgress: { pct: number; label: string } | null;
  preparing: Extract<LaunchState, { status: 'preparing' }> | null;
}

interface LaunchActionPresentation {
  progress: { pct: number; label: string; determinate: boolean } | null;
  usesInstallAction: boolean;
  label: string;
  icon: IconName;
  pct: number;
  disabled: boolean;
}

export function launchActionPresentation({
  launchAction,
  installQueued,
  installQueuedView,
  installProgress,
  preparing,
}: LaunchActionPresentationInput): LaunchActionPresentation {
  const progress = preparing
    ? { pct: 0, label: preparing.label, determinate: false }
    : installProgress
      ? // Until a first measured step there is no figure to show: the ring travels instead of sitting at 0.
        { ...installProgress, determinate: installProgress.pct > 0 }
      : null;
  const usesInstallAction = launchAction.primary_action === 'install';
  const label = progress?.label || (installQueued ? installQueuedView?.title || 'Queued' : launchAction.label);
  const waits = launchAction.primary_action === 'wait';
  const icon: IconName = progress || installQueued || waits ? 'clock' : usesInstallAction ? 'download' : 'play';
  const pct = progress?.determinate ? progress.pct : 0;
  const disabled = Boolean(progress) || installQueued || waits;
  return { progress, usesInstallAction, label, icon, pct, disabled };
}
