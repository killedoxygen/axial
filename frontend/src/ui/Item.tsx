import type { ComponentChildren, JSX } from 'preact';
import { IconButton } from './Atoms';
import { SelectionCheckbox } from './SelectionActionTray';
import { selectionToggleLabel } from './selection';

/* What every list row, card and dialog says a thing with. The row itself is a `.cp-row` or a table's `.cp-tr`;
   `item.css` holds how it lights and how these parts follow it. */

export function Item({
  art,
  title,
  tip,
  line,
  wrap,
  warn,
  select,
  children,
}: {
  art?: ComponentChildren;
  title: ComponentChildren;
  /** Told when the name is pointed at: a file's own name, a name cut short. */
  tip?: string;
  line?: ComponentChildren;
  /** The line is a reason, read whole instead of cut. */
  wrap?: boolean;
  /** The line is a reason that nothing else warns of. */
  warn?: boolean;
  /** The mark on the art's corner that selects it. */
  select?: { name: string; selected: boolean; onToggle: (event: MouseEvent) => void };
  /** What is unusual about it, after the name. */
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <span class="cp-item" data-wrap={wrap || warn} data-warn={warn}>
      {art != null && (
        <span class="cp-item-art">
          {art}
          {select && (
            <SelectionCheckbox
              over
              selected={select.selected}
              label={selectionToggleLabel(select.selected, select.name)}
              onToggle={(event) => {
                event.stopPropagation();
                select.onToggle(event);
              }}
            />
          )}
        </span>
      )}
      <span class="cp-item-text">
        <span class="cp-item-name">
          <strong title={tip}>{title}</strong>
          {children}
        </span>
        {line != null && line !== '' && <span class="cp-item-line">{line}</span>}
      </span>
    </span>
  );
}

/** An item's shape while it is on its way. */
export function ItemGhost({ art }: { art: ComponentChildren }): JSX.Element {
  return (
    <span class="cp-item cp-ghost" aria-hidden="true">
      <span class="cp-item-art">{art}</span>
      <span class="cp-item-text">
        <span />
        <span />
      </span>
    </span>
  );
}

/** A row's menu, quiet until the row is in hand. */
export function RowMenu({
  label = 'More',
  onOpen,
}: {
  label?: string;
  onOpen: (event: MouseEvent) => void;
}): JSX.Element {
  return (
    <IconButton
      class="cp-row-more"
      icon="dots"
      size={28}
      tooltip={label}
      onClick={(event) => {
        event.stopPropagation();
        onOpen(event);
      }}
    />
  );
}
