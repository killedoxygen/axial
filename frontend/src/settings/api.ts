import type { LocalPreferences } from '../app/local-state';
import { request } from '../platform/transport';
import type { ApplicationStatus } from '../generated/ApplicationStatus';
import type { ConfigPatch } from '../generated/ConfigPatch';
import type { ConfigView } from '../generated/ConfigView';
import type { FlagsResponse } from '../generated/FlagsResponse';
import type { SystemResourceResponse } from '../generated/SystemResourceResponse';

export function getConfig(): Promise<ConfigView> {
  return request('GET', '/config');
}

export function updateConfig(patch: ConfigPatch): Promise<ConfigView> {
  return request('PUT', '/config', patch);
}

const preferences = '/config/interface-preferences';

/** What the interface saved last, or null. */
export function getInterfacePreferences(): Promise<Partial<LocalPreferences> | null> {
  return request('GET', preferences);
}

export function saveInterfacePreferences(value: LocalPreferences): Promise<void> {
  return request('PUT', preferences, value);
}

export function getFlags(): Promise<FlagsResponse> {
  return request('GET', '/flags');
}

/** `enabled: null` removes the override. */
export function setFlag(key: string, enabled: boolean | null): Promise<FlagsResponse> {
  return request('PUT', `/flags/${encodeURIComponent(key)}`, { enabled });
}

export function applicationStatus(): Promise<ApplicationStatus> {
  return request('GET', '/status');
}

export function systemResources(): Promise<SystemResourceResponse> {
  return request('GET', '/system');
}
