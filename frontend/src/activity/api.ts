import { subscribeApiEvents } from '../platform/events';
import { request } from '../platform/transport';
import type { Activity } from '../generated/Activity';

const fault = (instanceId: string): string => `/instances/${encodeURIComponent(instanceId)}/fault`;

/** What Axial does in the background and what it found out about games that failed, now and after every change. */
export function subscribeActivity(onValue: (activity: Activity) => void): () => void {
  return subscribeApiEvents<Activity>('/activity/events', { allowBareEvents: true, onValue });
}

export function searchFault(instanceId: string): Promise<void> {
  return request('POST', `${fault(instanceId)}/search`);
}

export function stopFaultSearch(instanceId: string): Promise<void> {
  return request('DELETE', `${fault(instanceId)}/search`);
}

export function dismissFault(instanceId: string): Promise<void> {
  return request('DELETE', fault(instanceId));
}

/** Puts the settings aside that a mod or the game stops at. */
export function freshSettings(instanceId: string): Promise<void> {
  return request('POST', `${fault(instanceId)}/fresh-settings`);
}
