import type { JSX } from 'preact';
import { Button } from './Atoms';
import { Icon, type IconName } from './Icons';
import type { SelectionState } from './selection';
import { Tray } from './Tray';

export interface SelectionAction {
  label: string;
  icon?: IconName;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
}

export function SelectionActionTray({
  itemLabel = 'item',
  actions,
  ariaLabel,
  selection,
}: {
  itemLabel?: string;
  actions: SelectionAction[];
  ariaLabel?: string;
  selection: Pick<SelectionState<unknown>, 'selectedCount' | 'allSelected' | 'selectAll' | 'clear'>;
}): JSX.Element | null {
  const { selectedCount, allSelected, selectAll, clear } = selection;
  if (selectedCount <= 0) return null;
  const noun = selectedCount === 1 ? itemLabel : `${itemLabel}s`;

  return (
    <Tray
      name={ariaLabel ?? `${selectedCount} selected ${noun}`}
      label={`${selectedCount} ${noun} selected`}
      quiet={
        <>
          {!allSelected && (
            <Button variant="ghost" onClick={selectAll}>
              Select all
            </Button>
          )}
          <Button variant="ghost" onClick={clear}>
            Clear
          </Button>
        </>
      }
    >
      {actions.map((action) => (
        <Button
          key={action.label}
          variant={action.danger ? 'danger' : 'secondary'}
          icon={action.icon}
          disabled={action.disabled}
          onClick={action.onClick}
        >
          {action.label}
        </Button>
      ))}
    </Tray>
  );
}

export function SelectionCheckbox({
  selected,
  mixed = false,
  over = false,
  label,
  onToggle,
}: {
  selected: boolean;
  /** Some, not all, of what it stands for is selected. */
  mixed?: boolean;
  /** Laid over art: out of sight until what it stands on is pointed at or focused, or it is chosen. */
  over?: boolean;
  label: string;
  onToggle: (e: MouseEvent) => void;
}): JSX.Element {
  return (
    <button
      type="button"
      class={over ? 'cp-check cp-check--over' : 'cp-check'}
      data-sound={selected ? 'uncheck' : 'check'}
      data-selected={selected || mixed}
      aria-pressed={mixed ? 'mixed' : selected}
      aria-label={label}
      onClick={onToggle}
    >
      <Icon name={mixed ? 'minus' : 'check'} size={14} stroke={2.2} />
    </button>
  );
}
