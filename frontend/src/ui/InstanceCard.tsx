import type { JSX } from 'preact';
import { InstanceFacts, SessionChip } from './InstanceFacts';
import { InstanceTile, useTileHue } from './InstanceVisual';
import { Chip } from './Atoms';
import { Icon } from './Icons';
import { SelectionCheckbox } from './SelectionActionTray';
import { selectionToggleLabel } from './selection';
import { navigate, openCreate } from '../app/route';
import { launchActionOf } from '../launch/action';
import { launchSessions } from '../launch/state';
import { instanceInstallStatus } from '../install/status';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

/** Opens the instance on Enter or Space when the row or cover itself has focus, not a control inside it. */
export function openOnKey(e: KeyboardEvent, open: () => void): void {
  if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return;
  e.preventDefault();
  open();
}

/** A library cover: the instance's tile, its name, and its facts as chips. */
export function InstanceCard({
  inst,
  onContextMenu,
  selected,
  onToggleSelect,
}: {
  inst: EnrichedInstance;
  onContextMenu?: (e: MouseEvent) => void;
  selected?: boolean;
  onToggleSelect?: (e: MouseEvent) => void;
}): JSX.Element {
  const session = launchSessions.value[inst.id];
  const install = instanceInstallStatus(inst);
  const installLabel = install.state === 'queued' ? install.queuedItem?.title || install.label : 'Installing';
  const action = launchActionOf(inst).primary_action;
  const open = (): void => navigate({ name: 'instance', id: inst.id });
  const hue = useTileHue(inst);
  return (
    <div
      class="cp-cover"
      role="button"
      tabIndex={0}
      aria-label={install.installing ? `Open ${inst.name}. ${installLabel}` : `Open ${inst.name}`}
      data-installing={install.installing}
      data-selected={selected === true}
      onClick={open}
      onKeyDown={(e) => openOnKey(e, open)}
      onContextMenu={onContextMenu}
    >
      <div class="cp-cover-art cp-tile-ground" style={{ '--cp-tile-h': hue }}>
        <InstanceTile inst={inst} />
        {onToggleSelect && (
          <SelectionCheckbox
            over
            selected={selected === true}
            label={selectionToggleLabel(selected === true, inst.name)}
            onToggle={(e) => {
              e.stopPropagation();
              onToggleSelect(e);
            }}
          />
        )}
        {!install.installing && !session && (
          <span class="cp-cover-play" data-action={action} aria-hidden="true">
            <Icon name={action === 'launch' ? 'play' : action === 'wait' ? 'clock' : 'download'} size={12} />
          </span>
        )}
      </div>
      <strong class="cp-cover-name" title={inst.name}>
        {inst.name}
      </strong>
      <div class="cp-chips">
        {session ? (
          <SessionChip session={session} />
        ) : install.installing ? (
          <Chip tone="accent" icon={install.state === 'queued' ? 'clock' : 'download'}>
            {installLabel}
          </Chip>
        ) : (
          <InstanceFacts inst={inst} />
        )}
      </div>
    </div>
  );
}

export function NewInstanceCard(): JSX.Element {
  return (
    <button type="button" class="cp-cover cp-cover--new" onClick={openCreate}>
      <span class="cp-cover-art">
        <Icon name="plus" size={24} />
      </span>
      <strong class="cp-cover-name">New instance</strong>
    </button>
  );
}
