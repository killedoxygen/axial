import type { ComponentChildren, JSX } from 'preact';
import { Button, Empty } from './Atoms';
import { Item } from './Item';
import { InstanceFacts, instanceState } from './InstanceState';
import { InstanceTile, tileHue } from './InstanceVisual';
import { Icon } from './Icons';
import { SelectionCheckbox } from './SelectionActionTray';
import { selectionToggleLabel } from './selection';
import { navigate, openCreate } from '../app/route';
import { launchActionOf } from '../launch/action';
import { launchSessions } from '../launch/state';
import { pendingInstall } from '../instances/action';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

/** Opens the instance on Enter or Space when the row or cover itself has focus, not a control inside it. */
export function openOnKey(e: KeyboardEvent, open: () => void): void {
  if (e.target !== e.currentTarget || (e.key !== 'Enter' && e.key !== ' ')) return;
  e.preventDefault();
  open();
}

/** A cover: the instance's tile, its name, and its version or what is going on with it. */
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
  const pending = pendingInstall(inst);
  const action = launchActionOf(inst).primary_action;
  const open = (): void => navigate({ name: 'instance', id: inst.id });
  const hue = tileHue(inst);
  return (
    <div
      class="cp-cover"
      role="button"
      tabIndex={0}
      aria-label={pending ? `Open ${inst.name}. ${pending}` : `Open ${inst.name}`}
      aria-description={inst.version_display.summary_label}
      data-installing={pending !== null}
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
        {pending === null && !session && (
          <span class="cp-cover-play" data-action={action} aria-hidden="true">
            <Icon name={action === 'launch' ? 'play' : action === 'wait' ? 'clock' : 'download'} size={12} />
          </span>
        )}
      </div>
      <Item
        title={inst.name}
        tip={inst.name}
        line={<span class="cp-facts">{instanceState(inst) ?? <InstanceFacts inst={inst} />}</span>}
      />
    </div>
  );
}

export function NewInstanceCard(): JSX.Element {
  return (
    <button type="button" class="cp-cover cp-cover--new" onClick={openCreate}>
      <span class="cp-cover-art">
        <Icon name="plus" size={24} />
      </span>
      <Item title="New instance" />
    </button>
  );
}

/** Before the first one. `title` stands in for the plain words, such as the first welcome. */
export function NoInstances({ title = 'No instances yet' }: { title?: ComponentChildren }): JSX.Element {
  return (
    <Empty
      tone="accent"
      title={title}
      actions={
        <>
          <Button icon="plus" onClick={openCreate}>
            New instance
          </Button>
          <Button variant="secondary" icon="copy" onClick={() => navigate({ name: 'import' })}>
            Bring instances over
          </Button>
        </>
      }
    />
  );
}
