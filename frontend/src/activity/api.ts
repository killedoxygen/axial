import { request } from '../platform/transport';

const fault = (instanceId: string): string => `/instances/${encodeURIComponent(instanceId)}/fault`;

export function searchFault(instanceId: string): Promise<void> {
  return request('POST', `${fault(instanceId)}/search`);
}

export function stopFaultSearch(instanceId: string): Promise<void> {
  return request('DELETE', `${fault(instanceId)}/search`);
}

export function dismissFault(instanceId: string): Promise<void> {
  return request('DELETE', fault(instanceId));
}

/** The player knows these mods, so the game may start with them. */
export function trustMods(instanceId: string): Promise<void> {
  return request('POST', `${fault(instanceId)}/trust`);
}

/** Puts the settings aside that a mod or the game stops at. */
export function freshSettings(instanceId: string): Promise<void> {
  return request('POST', `${fault(instanceId)}/fresh-settings`);
}
