import { handleInstallClick } from '../install/queue';
import { instanceInstallStatus } from '../install/status';
import { launchActionOf } from '../launch/action';
import { killGame, launchGame } from '../launch/controller';
import { launchSessionCanStop } from '../launch/presenters';
import { launchSessions, launchState } from '../launch/state';
import type { IconName } from '../ui/Icons';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { resumeInstanceSetup } from './setup';
import { selectInstance } from './state';

/** What an instance waits for before it can be played, or null when nothing of it is installing. */
export function pendingInstall(inst: EnrichedInstance): string | null {
  const install = instanceInstallStatus(inst);
  if (install.state === 'queued') return install.queuedItem?.title || install.label;
  // Just after an install the row is still as it was before it; it stays busy until it is re-read.
  return install.installing || (install.settling && inst.launch_action.primary_action === 'install')
    ? 'Installing'
    : null;
}

export function installInstance(inst: EnrichedInstance): void {
  if (inst.launch_action.state_id === 'setup_pending') {
    void resumeInstanceSetup(inst.id);
    return;
  }
  const { item } = instanceInstallStatus(inst);
  if (!item) return;
  selectInstance(inst.id);
  handleInstallClick(item);
}

export interface InstanceAction {
  kind: 'play' | 'install' | 'wait' | 'stop';
  label: string;
  icon: IconName;
  /** What it waits for, when the label is too short to say it. */
  title?: string;
  disabled: boolean;
  run: () => void;
}

/** The one thing to do with an instance now, for every row and menu that offers it. */
export function instanceActionOf(inst: EnrichedInstance): InstanceAction {
  const session = launchSessions.value[inst.id];
  if (session) {
    const disabled = !launchSessionCanStop(session) || session.phase === 'stopping';
    return { kind: 'stop', label: 'Stop', icon: 'stop', disabled, run: () => void killGame(inst.id) };
  }
  const pending = pendingInstall(inst);
  if (pending) {
    const icon = instanceInstallStatus(inst).queuedItem ? 'clock' : 'download';
    return { kind: 'wait', label: pending, icon, disabled: true, run: () => {} };
  }
  const { primary_action, label } = launchActionOf(inst);
  switch (primary_action) {
    case 'wait':
      return { kind: 'wait', label: 'Waiting', icon: 'clock', title: label, disabled: true, run: () => {} };
    case 'install':
      return { kind: 'install', label, icon: 'download', disabled: false, run: () => installInstance(inst) };
    case 'launch': {
      const disabled = launchState.value.status === 'preparing';
      return { kind: 'play', label, icon: 'play', disabled, run: () => void launchGame(inst.id) };
    }
  }
}
