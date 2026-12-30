import type { ComponentChildren, JSX } from 'preact';
import { Toggle } from './Atoms';

/** Back to what it was before it was changed. */
export function Reset({ what, onReset }: { what: string; onReset: () => void }): JSX.Element {
  return (
    <button type="button" class="cp-reset" data-sound="quiet" aria-label={`Reset ${what}`} onClick={onReset}>
      Reset
    </button>
  );
}

/** A setting: its name, with Reset once it has a value of its own, and its control underneath. */
export function Field({
  name,
  onReset,
  wide,
  note,
  children,
}: {
  name: string;
  onReset?: () => void;
  /** Takes the whole line. */
  wide?: boolean;
  /** What the player has to know about the value it has now. */
  note?: string;
  children: ComponentChildren;
}): JSX.Element {
  return (
    <div class="cp-setting" data-wide={wide || undefined} role="group" aria-label={name}>
      <div class="cp-setting-name">
        {name}
        {onReset && <Reset what={name} onReset={onReset} />}
      </div>
      {children}
      {note && <p>{note}</p>}
    </div>
  );
}

/** A setting that is on or off: the switch, its name beside it, and what it does where the name does not say it. */
export function Switch({
  name,
  note,
  on,
  disabled,
  onChange,
}: {
  name: string;
  note?: string;
  on: boolean;
  disabled?: boolean;
  onChange: () => void;
}): JSX.Element {
  return (
    <label class="cp-switch">
      <Toggle on={on} disabled={disabled} ariaLabel={name} onChange={onChange} />
      <span>
        {name}
        {note && <small>{note}</small>}
      </span>
    </label>
  );
}
