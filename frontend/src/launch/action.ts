import { activeDownload } from '../install/queue';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { InstanceLaunchAction } from '../generated/InstanceLaunchAction';

export type LaunchAction = Omit<InstanceLaunchAction, 'primary_action'> & {
  primary_action: InstanceLaunchAction['primary_action'] | 'wait';
};

/** What an instance offers now. Play waits for an installation that changes the shared game files or the instance. */
export function launchActionOf(inst: EnrichedInstance): LaunchAction {
  const running = activeDownload.value;
  const held = running && (running.kind !== 'content' || running.item.content?.instance_id === inst.id);
  return held && inst.launch_action.primary_action === 'launch'
    ? { ...inst.launch_action, quick_play: false, label: `Waiting for ${running.displayName}`, primary_action: 'wait' }
    : inst.launch_action;
}
