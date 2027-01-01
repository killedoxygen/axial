import { apiResourceUrl, request, sendContentFile, type ContentFile } from '../platform/transport';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { InstanceLogTailResponse } from '../generated/InstanceLogTailResponse';
import type { InstanceModMetadata } from '../generated/InstanceModMetadata';
import type { InstancePackInfo } from '../generated/InstancePackInfo';
import type { InstancePatch } from '../generated/InstancePatch';
import type { InstanceResourcesResponse } from '../generated/InstanceResourcesResponse';
import type { InstanceWorldInfo } from '../generated/InstanceWorldInfo';
import type { JavaRuntimesResponse } from '../generated/JavaRuntimesResponse';
import type { ModImportResponse } from '../generated/ModImportResponse';
import type { CreateInstanceResponse } from '../generated/CreateInstanceResponse';
import type { ResourceCommand } from '../generated/ResourceCommand';
import type { StatusResponse } from '../generated/StatusResponse';

const instance = (id: string): string => `/instances/${encodeURIComponent(id)}`;
const named = (id: string, folder: string, name: string): string =>
  `${instance(id)}/${folder}/${encodeURIComponent(name)}`;

export function updateInstance(id: string, patch: InstancePatch): Promise<EnrichedInstance> {
  return request('PUT', instance(id), patch);
}

export function duplicateInstance(id: string): Promise<unknown> {
  return request('POST', `${instance(id)}/duplicate`, {});
}

export function resumeSetup(id: string): Promise<CreateInstanceResponse> {
  return request('POST', `${instance(id)}/setup/resume`, {});
}

export function deleteInstance(id: string, keepFiles: boolean): Promise<void> {
  return request('DELETE', `${instance(id)}?keep_files=${keepFiles}`);
}

/** Shows the folder that all instances share. */
export function openLibraryFolder(): Promise<StatusResponse> {
  return request('POST', '/instances/open-folder');
}

export function openFolder(id: string, sub?: string): Promise<StatusResponse> {
  const query = sub ? `?${new URLSearchParams({ sub })}` : '';
  return request('POST', `${instance(id)}/open-folder${query}`);
}

export function listJavaRuntimes(): Promise<JavaRuntimesResponse> {
  return request('GET', '/java');
}

export function resources(id: string): Promise<InstanceResourcesResponse> {
  return request('GET', `${instance(id)}/resources`);
}

export function worlds(id: string): Promise<InstanceWorldInfo[]> {
  return request('GET', `${instance(id)}/worlds`);
}

export function modMetadata(id: string): Promise<InstanceModMetadata[]> {
  return request('GET', `${instance(id)}/mods/metadata`);
}

/** The instance folders whose packs the game selects in its own menus. */
export type PackFolder = 'resourcepacks' | 'shaderpacks';

export function packs(id: string, folder: PackFolder): Promise<InstancePackInfo[]> {
  return request('GET', `${instance(id)}/${folder}`);
}

export function deletePack(id: string, folder: PackFolder, name: string): Promise<ResourceCommand> {
  return request('DELETE', named(id, folder, name));
}

export function setModEnabled(
  id: string,
  name: string,
  enabled: boolean,
  withDependents: boolean,
): Promise<ResourceCommand> {
  return request('PUT', named(id, 'mods', name), withDependents ? { enabled, with_dependents: true } : { enabled });
}

/** One jar per request, so a refusal names its own file. */
export function importMod(id: string, file: ContentFile): Promise<ModImportResponse> {
  return sendContentFile(`${instance(id)}/mods/import`, file);
}

export function deleteMod(id: string, name: string): Promise<ResourceCommand> {
  return request('DELETE', named(id, 'mods', name));
}

export function renameWorld(id: string, name: string, next: string): Promise<ResourceCommand> {
  return request('PUT', named(id, 'worlds', name), { name: next });
}

export function deleteWorld(id: string, name: string): Promise<ResourceCommand> {
  return request('DELETE', named(id, 'worlds', name));
}

export function backupWorld(id: string, name: string): Promise<ResourceCommand> {
  return request('POST', `${named(id, 'worlds', name)}/backup`, {});
}

export function renameScreenshot(id: string, name: string, next: string): Promise<ResourceCommand> {
  return request('PUT', named(id, 'screenshots', name), { name: next });
}

export function deleteScreenshot(id: string, name: string): Promise<ResourceCommand> {
  return request('DELETE', named(id, 'screenshots', name));
}

export function screenshotUrl(id: string, name: string): string {
  return apiResourceUrl(`${named(id, 'screenshots', name)}/file`);
}

export function logTail(id: string, name: string): Promise<InstanceLogTailResponse> {
  return request('GET', named(id, 'logs', name));
}

/** The folders whose files carry their own art. */
export type ArtFolder = 'mods' | 'resourcepacks' | 'worlds';

/** The revision is in the address, so each one is fetched once. */
export function fileArtUrl(id: string, folder: ArtFolder, name: string, revision: string): string {
  return apiResourceUrl(`${named(id, folder, name)}/icon?v=${encodeURIComponent(revision)}`);
}
