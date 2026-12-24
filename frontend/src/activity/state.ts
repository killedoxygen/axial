import { signal } from '@preact/signals';
import { errMessage, showError } from '../app/toast';
import type { Activity } from '../generated/Activity';
import type { Fault } from '../generated/Fault';
import { clearLaunchNotice } from '../launch/state';
import { dismissFault, freshSettings, searchFault, stopFaultSearch, subscribeActivity, trustMods } from './api';

export const activity = signal<Activity>({ preparing: null, faults: [] });

function apply(next: Activity): void {
  // What was read about a failed game says more than the plain notice of its end, and it also outlives it.
  for (const fault of [...activity.value.faults, ...next.faults])
    if (fault.state.kind !== 'reading') clearLaunchNotice(fault.instance_id);
  activity.value = next;
}

let unsubscribe: (() => void) | null = null;

export function followActivity(): void {
  unsubscribe ??= subscribeActivity(apply);
}

export function faultOf(instanceId: string): Fault | undefined {
  return activity.value.faults.find((fault) => fault.instance_id === instanceId);
}

/** What a search has settled, or is about to. Until then the player has a broken game and no answer. */
const LOOKED_INTO: ReadonlySet<Fault['state']['kind']> = new Set([
  'searching',
  'found',
  'settings',
  'fine',
  'not_mods',
]);

export const isCrash = (fault: Fault): boolean => !LOOKED_INTO.has(fault.state.kind);

/** What a command changed comes back through the stream. */
const command =
  (send: (instanceId: string) => Promise<void>) =>
  async (instanceId: string): Promise<void> => {
    try {
      await send(instanceId);
    } catch (error) {
      showError(errMessage(error));
    }
  };

export const startSearch = command(searchFault);
export const stopSearch = command(stopFaultSearch);
export const resetSettings = command(freshSettings);
export const allowMods = command(trustMods);
/** The player has read it, or acted on it. */
export const closeFault = command(async (instanceId) => {
  clearLaunchNotice(instanceId);
  return dismissFault(instanceId);
});
