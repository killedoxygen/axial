import { nativeCommands } from '../platform/native';
import { apiResourceUrl, request } from '../platform/transport';
import type { ImportLauncher } from '../generated/ImportLauncher';
import type { StartImportRequest } from '../generated/StartImportRequest';

/** The launchers that have something to bring over. Quick, and it asks the player nothing. */
export function importLaunchers(): Promise<ImportLauncher[]> {
  return request('GET', '/import/launchers');
}

export function lookForInstances(): Promise<void> {
  return request('POST', '/import/look');
}

export function startImport(body: StartImportRequest): Promise<void> {
  return request('POST', '/import/start', body);
}

export function stopImport(): Promise<void> {
  return request('POST', '/import/stop');
}

export function importPictureUrl(id: number): string {
  return apiResourceUrl(`/import/${id}/picture`);
}

/** Opens the desktop app's folder picker and looks in the folder. False when the player chose none. */
export async function chooseImportFolder(): Promise<boolean> {
  return (await nativeCommands()?.invoke('choose_import_folder')) === true;
}
