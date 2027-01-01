import type { ComponentChildren, HTMLAttributes, JSX } from 'preact';
import { Button, IconButton } from './Atoms';
import { Face, type FaceTone } from './Face';

export interface DialogProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'children' | 'ref' | 'class'> {
  title: string;
  titleId?: string;
  face?: FaceTone;
  /** What it says under its title. */
  lead?: ComponentChildren;
  /** Holds more than a question. */
  wide?: boolean;
  /** A question has this beside its answers; without it the dialog is closed at its top. */
  cancel?: string;
  busy?: boolean;
  onClose?: () => void;
  /** What stands at the left of the foot: other ways on, or what the answer comes to. */
  quiet?: ComponentChildren;
  actions: ComponentChildren;
  cardRef?: { current: HTMLDivElement | null };
  children?: ComponentChildren;
}

/** The inside of every dialog: what it is about, what it holds, and at the foot what can be done. */
export function DialogCard({
  title,
  titleId,
  face,
  lead,
  wide,
  cancel,
  busy,
  onClose,
  quiet,
  actions,
  cardRef,
  children,
  ...rest
}: DialogProps): JSX.Element {
  return (
    <div {...rest} ref={cardRef} class="cp-dialog cp-pop" data-wide={wide || undefined}>
      <header class="cp-dialog-head">
        <h2 id={titleId}>
          {face && <Face tone={face} />}
          {title}
        </h2>
        {lead && <p>{lead}</p>}
      </header>
      {children && <div class="cp-dialog-body">{children}</div>}
      <footer class="cp-dialog-foot">
        {quiet && <div class="cp-dialog-quiet">{quiet}</div>}
        {cancel && (
          <Button variant="secondary" disabled={busy} onClick={onClose}>
            {cancel}
          </Button>
        )}
        {actions}
      </footer>
      {!cancel && onClose && (
        <IconButton class="cp-dialog-x" icon="x" tooltip="Close" disabled={busy} onClick={onClose} />
      )}
    </div>
  );
}
