import { errMessage, toast, toastFolder } from '../../app/toast';
import {
  deleteInstance,
  duplicateInstance as duplicateInstanceCommand,
  openFolder,
  openLibraryFolder,
  updateInstance,
} from '../api';
import { isApiError } from '../../platform/transport';
import { prompt, showChoice } from '../../ui/Dialog';
import { updateInstanceInList } from '../state';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import { partialFailureMessage, runBulkMutation } from './bulk-actions';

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
    await deleteInstance(inst.id, keepFiles);
    if (keepFiles)
      toastFolder('Instance removed', `Its files are still in instances/${inst.id}.`, () =>
        openInstanceFolder(inst.id),
      );
    else toast('Instance deleted');
    onDone?.();
  } catch (err) {
    // A lost answer says nothing about the removal. The list shows what became of it.
    if (isApiError(err)) toast(`Could not remove the instance: ${errMessage(err)}`, 'err');
    else {
      const message = 'Could not confirm the removal. Check Instances before trying again.';
      toast(message, 'err', { detail: errMessage(err) });
    }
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
      action: (inst) => deleteInstance(inst.id, keepFiles),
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
