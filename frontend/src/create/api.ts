import { isApiError, request, sendContentFile, type ContentFile } from '../platform/transport';
import type { CreateInstanceRequest } from '../generated/CreateInstanceRequest';
import type { CreateInstanceResponse } from '../generated/CreateInstanceResponse';
import type { CreateLoaderBuildsView } from '../generated/CreateLoaderBuildsView';
import type { CreateView } from '../generated/CreateView';
import type { ModpackTarget } from '../generated/ModpackTarget';

export function createView(source: string): Promise<CreateView> {
  return request('GET', `/instances/create-view?source=${encodeURIComponent(source)}`);
}

export function loaderBuilds(source: string, minecraftVersion: string): Promise<CreateLoaderBuildsView> {
  const query = new URLSearchParams({ source, minecraft_version: minecraftVersion });
  return request('GET', `/instances/create-view/loader-builds?${query}`);
}

/** Ending the request stops the download. */
export async function prepareDownloads(version: string, signal: AbortSignal): Promise<boolean> {
  try {
    await request('POST', '/install/prepare', version, signal);
  } catch (error) {
    return isApiError(error) && error.status === 507;
  }
  return false;
}

export function createInstance(body: CreateInstanceRequest): Promise<CreateInstanceResponse> {
  return request('POST', '/instances', body);
}

export function executeSetup(planId: string, create: CreateInstanceRequest): Promise<CreateInstanceResponse> {
  return request('POST', '/instances/setup', { plan_id: planId, create });
}

export function createFromModpack(
  canonicalId: string,
  versionId: string,
  create: CreateInstanceRequest,
): Promise<CreateInstanceResponse> {
  return request('POST', '/instances/modpack', { canonical_id: canonicalId, version_id: versionId, create });
}

/** Identifies a local `.mrpack` so it can be set up through the ordinary modpack flow. */
export function identifyModpackFile(file: ContentFile): Promise<ModpackTarget> {
  return sendContentFile('/content/modpack/file', file);
}
