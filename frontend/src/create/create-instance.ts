import { errMessage, toast } from '../app/toast';
import { navigate } from '../app/route';
import { addInstance, instances } from '../instances/state';
import { applyInstallQueueResponse, refreshInstallQueue } from '../install/queue';
import { createResultToastMessage } from './presenters';
import { createFromModpack, createInstance as createInstanceCommand, executeSetup } from './api';
import type { CreateInstanceRequest } from '../generated/CreateInstanceRequest';
import type { CreateInstanceResponse } from '../generated/CreateInstanceResponse';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

export type InitialInstanceSettings = Pick<
  CreateInstanceRequest,
  'max_memory_mb' | 'art_seed' | 'window_width' | 'window_height' | 'jvm_preset_id' | 'auto_optimize'
>;

export interface CreateInstanceArgs {
  name: string;
  selectionId: string;
  icon: string;
  accent: string;
  initialSettings?: InitialInstanceSettings;
  setupPlanId?: string;
  modpack?: { canonicalId: string; versionId: string };
  openIfCurrent?: () => boolean;
}

export interface CreateInstanceResult {
  ok: boolean;
  instance?: EnrichedInstance;
  error?: string;
}

export async function createInstance(args: CreateInstanceArgs): Promise<CreateInstanceResult> {
  const { selectionId, icon, accent } = args;
  const baseName = args.name.trim();
  if (!baseName) return { ok: false, error: 'Name is required' };
  if (!selectionId) return { ok: false, error: 'Version is required' };

  const expectedInstances = instances.value;
  const refreshLibrary = () => refreshInstallQueue({ connectActive: true, requireInstalledState: true });
  let res: CreateInstanceResponse;
  try {
    const body: CreateInstanceRequest = {
      name: baseName,
      selection_id: selectionId,
      icon,
      accent,
      ...(args.initialSettings ?? {}),
    };
    res = args.modpack
      ? await createFromModpack(args.modpack.canonicalId, args.modpack.versionId, body)
      : args.setupPlanId
        ? await executeSetup(args.setupPlanId, body)
        : await createInstanceCommand(body);
    if (!res?.id || !res.view_model) throw new Error('The launcher received an incomplete creation response.');
  } catch (err: unknown) {
    const message = errMessage(err);
    // An already installed version can create an instance without advancing the download queue.
    try {
      await refreshLibrary();
      toast('Could not confirm creation. Check Instances before trying again.', 'err', { detail: message });
    } catch (error) {
      toast('Could not confirm creation. Reopen the launcher to check Instances.', 'err', {
        detail: `${message} Library refresh failed: ${errMessage(error)}`,
      });
    }
    return { ok: false, error: message };
  }

  let queueError: string | null = null;
  if (res.install_queue) {
    try {
      await applyInstallQueueResponse(res.install_queue, { connectActive: true });
    } catch (error: unknown) {
      // Creation is already confirmed. A progress connection failure must not
      // leave the create form available to repeat the accepted mutation.
      queueError = errMessage(error);
    }
  }
  let created = instances.value.find((instance) => instance.id === res.id);
  if (!created) {
    if (instances.value === expectedInstances) {
      created = res;
      addInstance(created);
    } else {
      try {
        await refreshLibrary();
      } catch (error: unknown) {
        queueError = errMessage(error);
      }
      created = instances.value.find((instance) => instance.id === res.id);
    }
  }
  toast(createResultToastMessage(res.view_model), res.view_model.tone);
  if (queueError) toast(`Instance created, but download status could not be refreshed: ${queueError}`, 'err');
  if (created && args.openIfCurrent?.()) navigate({ name: 'instance', id: created.id });

  return { ok: true, instance: created };
}
