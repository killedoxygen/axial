import { prompt } from '../../ui/Dialog';
import { launchActionOf } from '../../launch/action';
import { instanceActionOf } from '../action';
import { quickPlay } from '../../launch/controller';
import { openContextMenu, type ContextMenuItem } from '../../ui/ContextMenu';
import { navigate } from '../../app/route';
import type { EnrichedInstance } from '../../generated/EnrichedInstance';
import { deleteInstanceFlow, duplicateInstance, openInstanceFolder, renameInstance } from './instance-actions';

export async function joinServer(inst: EnrichedInstance): Promise<void> {
  const address = await prompt('Server address', '', {
    title: `Join with ${inst.name}`,
    confirmText: 'Join server',
    validate: (value) => (value.trim() ? null : 'Enter a server address.'),
  });
  if (address?.trim()) await quickPlay(inst, { kind: 'server', address: address.trim() });
}

export function instanceMenuItems(inst: EnrichedInstance): ContextMenuItem[] {
  const { icon, label, title, disabled, run } = instanceActionOf(inst);
  return [
    { icon, label: title ?? label, disabled, onSelect: run },
    { icon: 'arrow-right', label: 'Open', onSelect: () => navigate({ name: 'instance', id: inst.id }) },
    ...(launchActionOf(inst).quick_play
      ? [{ icon: 'globe' as const, label: 'Join server', onSelect: () => void joinServer(inst) }]
      : []),
    { icon: 'folder', label: 'Open folder', onSelect: () => void openInstanceFolder(inst.id) },
    { icon: 'copy', label: 'Duplicate', onSelect: () => void duplicateInstance(inst) },
    { icon: 'edit', label: 'Rename', onSelect: () => void renameInstance(inst) },
    { label: '', onSelect: () => {}, divider: true },
    { icon: 'trash', label: 'Delete', onSelect: () => void deleteInstanceFlow(inst), danger: true },
  ];
}

export function openInstanceContextMenu(e: MouseEvent, inst: EnrichedInstance): void {
  openContextMenu(e, instanceMenuItems(inst));
}
