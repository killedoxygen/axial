import { errMessage, toast } from '../app/toast';
import { createResultToastMessage } from '../create/presenters';
import { resumeSetup } from './api';

const resuming = new Set<string>();

export async function resumeInstanceSetup(instanceId: string): Promise<void> {
  if (resuming.has(instanceId)) return;
  resuming.add(instanceId);
  try {
    const { view_model: result } = await resumeSetup(instanceId);
    toast(createResultToastMessage(result), result.tone);
  } catch (error) {
    toast(`Could not resume setup: ${errMessage(error)}`, 'err');
  } finally {
    resuming.delete(instanceId);
  }
}
