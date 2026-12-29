import { errMessage, toast } from '../app/toast';
import { navigate } from '../app/route';
import { libraryShows } from '../instances/state';
import { isApiError } from '../platform/transport';
import { createResultToastMessage } from './presenters';
import { createFromModpack, createInstance as createInstanceCommand, executeSetup } from './api';
import type { CreateInstanceRequest } from '../generated/CreateInstanceRequest';
import type { CreateInstanceResponse } from '../generated/CreateInstanceResponse';

export type InitialInstanceSettings = Pick<
  CreateInstanceRequest,
  | 'art_seed'
  | 'max_memory_mb'
  | 'window_width'
  | 'window_height'
  | 'jvm_preset_id'
  | 'performance_mode'
  | 'auto_optimize'
>;

export interface CreateInstanceArgs {
  name: string;
  selectionId: string;
  icon: string;
  initialSettings?: InitialInstanceSettings;
  setupPlanId?: string;
  modpack?: { canonicalId: string; versionId: string };
  openIfCurrent?: () => boolean;
}

export type CreateInstanceResult = { ok: true; id: string } | { ok: false; error: string };

export async function createInstance(args: CreateInstanceArgs): Promise<CreateInstanceResult> {
  const { selectionId, icon } = args;
  const baseName = args.name.trim();
  if (!baseName) return { ok: false, error: 'Name is required' };
  if (!selectionId) return { ok: false, error: 'Version is required' };

  const body: CreateInstanceRequest = {
    name: baseName,
    selection_id: selectionId,
    icon,
    ...(args.initialSettings ?? {}),
  };
  let created: CreateInstanceResponse;
  try {
    created = args.modpack
      ? await createFromModpack(args.modpack.canonicalId, args.modpack.versionId, body)
      : args.setupPlanId
        ? await executeSetup(args.setupPlanId, body)
        : await createInstanceCommand(body);
  } catch (err: unknown) {
    const error = errMessage(err);
    toast(
      isApiError(err)
        ? 'Could not create the instance.'
        : 'Could not confirm creation. Check Instances before trying again.',
      'err',
      { detail: error },
    );
    return { ok: false, error };
  }

  const { id, view_model: result } = created;
  await libraryShows((instances) => instances.some((instance) => instance.id === id));
  toast(createResultToastMessage(result), result.tone);
  if (args.openIfCurrent?.()) navigate({ name: 'instance', id });
  return { ok: true, id };
}
