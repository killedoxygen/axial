import { errMessage, toast, toastFolder } from '../../app/toast';
import {
  deleteInstance,
  deletionStatus,
  duplicateInstance as duplicateInstanceCommand,
  openFolder,
  openLibraryFolder,
  updateInstance,
  type Removal,
} from '../api';
import { isApiError } from '../../platform/transport';
import { prompt, showChoice } from '../../ui/Dialog';
import { unfinishedRemovals, updateInstanceInList } from '../state';
import type { DeleteIntent } from '../../generated/DeleteIntent';
import type { DeletionSnapshot } from '../../generated/DeletionSnapshot';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import { partialFailureMessage, runBulkMutation } from './bulk-actions';

function removalResultMessage(result: DeletionSnapshot): string {
  if (result.status === 'aborted') return 'The removal was aborted. The instance and its files were preserved.';
  if (result.status === 'pending_restore')
    return 'The removal was interrupted before completion. Review the restore action in Instances.';
  if (result.status === 'cleanup_pending')
    return 'The instance removal is awaiting file cleanup. Review the cleanup action in Instances.';
  return 'Instance deleted';
}

function reportRemoval(result: DeletionSnapshot): void {
  if (result.status === 'removed' && result.intent === 'keep_files') {
    const id = result.instance_id;
    toastFolder('Instance removed', `Its files are still in instances/${id}.`, () => openInstanceFolder(id));
  } else toast(removalResultMessage(result), result.status === 'removed' ? 'ok' : 'info');
}

/** A removal is sent once. When its answer gets lost, how it stands is asked for. */
async function remove(removal: Removal): Promise<DeletionSnapshot> {
  try {
    return await deleteInstance(removal);
  } catch (error) {
    if (isApiError(error)) throw error;
    return await deletionStatus(removal.operation_id).catch(() => {
      throw error;
    });
  }
}

const removeInstance = (instanceId: string, intent: DeleteIntent): Promise<DeletionSnapshot> =>
  remove({ operation_id: crypto.randomUUID(), instance_id: instanceId, intent });

/** Finishes or undoes a removal that stopped halfway, with the choice it was started with. */
export async function finishRemoval(removal: DeletionSnapshot, onDone?: () => void): Promise<void> {
  const restore = removal.status === 'pending_restore';
  const choice = await showChoice<'continue'>(
    restore
      ? 'The earlier removal did not commit. Restore the instance and its files using that same operation. This does not start another deletion.'
      : removal.intent === 'keep_files'
        ? 'Finish the earlier launcher removal. Its original choice to keep files on disk will be preserved.'
        : 'The earlier removal already committed. Finish deleting its remaining files using that same operation.',
    [
      {
        value: 'continue',
        label: restore ? 'Restore instance' : 'Finish cleanup',
        variant: restore ? 'secondary' : 'danger',
      },
    ],
    { title: restore ? 'Restore interrupted removal' : 'Finish interrupted removal' },
  );
  if (!choice) return;
  try {
    const result = await remove(removal);
    reportRemoval(result);
    if (result.status === 'removed') onDone?.();
  } catch (error) {
    toast(`Could not recover the removal: ${errMessage(error)}`, 'err');
  }
}

export async function openInstanceFolder(id: string, sub?: string): Promise<void> {
  await showFolder(() => openFolder(id, sub));
}

async function showFolder(open: () => Promise<unknown>): Promise<void> {
  try {
    await open();
  } catch (err) {
    toast(`Could not open the instance folder: ${errMessage(err)}`, 'err');
  }
}

export async function renameInstance(inst: EnrichedInstance): Promise<void> {
  const next = await prompt('New name for this instance', inst.name, {
    title: 'Rename instance',
    confirmText: 'Rename',
  });
  if (!next || next === inst.name) return;
  try {
    const res = await updateInstance(inst.id, { name: next });
    updateInstanceInList(res);
    toast('Renamed');
  } catch (err) {
    toast(`Could not rename the instance: ${errMessage(err)}`, 'err');
  }
}

export async function duplicateInstance(inst: EnrichedInstance): Promise<void> {
  try {
    await duplicateInstanceCommand(inst.id);
    toast('Duplicated');
  } catch (err) {
    toast(`Could not duplicate the instance: ${errMessage(err)}`, 'err');
  }
}

export async function deleteInstanceFlow(inst: EnrichedInstance, onDone?: () => void): Promise<void> {
  const unfinished = unfinishedRemovals.value.find((removal) => removal.instance_id === inst.id);
  if (unfinished) return finishRemoval(unfinished, onDone);
  const choice = await showChoice<'keep-files' | 'delete-files'>(
    `Remove "${inst.name}" from the launcher but keep files on disk, or delete the instance and its saves, mods, and config.`,
    [
      { value: 'keep-files', label: 'Remove, keep files', variant: 'secondary' },
      { value: 'delete-files', label: 'Delete instance and files', variant: 'danger' },
    ],
    { title: 'Remove instance' },
  );
  if (!choice) return;
  const keepFiles = choice === 'keep-files';
  try {
    const result = await removeInstance(inst.id, keepFiles ? 'keep_files' : 'delete_files');
    reportRemoval(result);
    if (result.status === 'removed') onDone?.();
  } catch (err) {
    toast(`Could not remove the instance: ${errMessage(err)}`, 'err');
  }
}

export async function deleteInstancesFlow(selected: EnrichedInstance[], onDone?: () => void): Promise<void> {
  if (selected.length === 0) return;
  if (selected.length === 1) {
    await deleteInstanceFlow(selected[0]!, onDone);
    return;
  }
  const choice = await showChoice<'keep-files' | 'delete-files'>(
    `Remove ${selected.length} instances from the launcher. You can keep files on disk, or delete the selected instances and their saves, mods, and config.`,
    [
      { value: 'keep-files', label: 'Remove, keep files', variant: 'secondary' },
      { value: 'delete-files', label: 'Delete instances and files', variant: 'danger' },
    ],
    { title: 'Remove selected instances' },
  );
  if (!choice) return;
  const keepFiles = choice === 'keep-files';
  try {
    await runBulkMutation({
      items: selected,
      action: async (inst) => {
        const result = await removeInstance(inst.id, keepFiles ? 'keep_files' : 'delete_files');
        if (result.status !== 'removed') throw new Error(removalResultMessage(result));
      },
      success: (count) => (keepFiles ? null : `${count} instances deleted`),
      partial: (done, total, err) => partialFailureMessage('Removal', done, total, err),
      onDone: () => {
        if (keepFiles) {
          const message = `${selected.length} instances removed`;
          toastFolder(message, 'Their files are still in the folder instances.', () => showFolder(openLibraryFolder));
        }
        onDone?.();
      },
    });
  } catch (error) {
    toast(errMessage(error), 'err');
  }
}
