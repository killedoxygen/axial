import { request } from '../platform/transport';
import type { UpdateInfo } from '../generated/UpdateInfo';

export function checkForUpdate(): Promise<UpdateInfo> {
  return request('GET', '/update');
}

export function downloadUpdate(version: string): Promise<void> {
  return request('POST', '/update/download', { version });
}

export function applyUpdate(): Promise<void> {
  return request('POST', '/update/apply');
}
