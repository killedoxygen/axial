import type { SessionSnapshot } from '../generated/SessionSnapshot';
import type { LaunchAction } from './action';
import type { LaunchState } from './state';
import type { IconName } from '../ui/Icons';

type LaunchSessionPresentationInput = Pick<SessionSnapshot, 'view_model' | 'process_alive' | 'stop_allowed'>;

export function launchSessionIsPlaying(session: LaunchSessionPresentationInput | undefined): boolean {
  return session?.view_model.playing === true;
}

export function launchSessionCanStop(session: LaunchSessionPresentationInput | undefined): boolean {
  return session?.stop_allowed === true;
}

export function launchSessionHasLiveProcess(session: LaunchSessionPresentationInput | undefined): boolean {
  return session?.process_alive === true;
}

export function launchSessionActivityLabel(session: LaunchSessionPresentationInput | undefined): string {
  const backendLabel = session?.view_model.label.trim();
  if (backendLabel) return backendLabel;
  return 'Preparing launch';
}

interface LaunchActionPresentationInput {
  launchAction: LaunchAction;
  installQueued: boolean;
  installing: boolean;
  preparing: Extract<LaunchState, { status: 'preparing' }> | null;
}

interface LaunchActionPresentation {
  usesInstallAction: boolean;
  label: string;
  icon: IconName;
  disabled: boolean;
}

/** While its files install, the button only says so: the page below names the step and how far it is. */
export function launchActionPresentation({
  launchAction,
  installQueued,
  installing,
  preparing,
}: LaunchActionPresentationInput): LaunchActionPresentation {
  const usesInstallAction = launchAction.primary_action === 'install';
  const label = preparing?.label || (installing ? 'Installing' : installQueued ? 'Queued' : launchAction.label);
  const disabled = Boolean(preparing) || installing || installQueued || launchAction.primary_action === 'wait';
  const icon: IconName = disabled ? 'clock' : usesInstallAction ? 'download' : 'play';
  return { usesInstallAction, label, icon, disabled };
}
