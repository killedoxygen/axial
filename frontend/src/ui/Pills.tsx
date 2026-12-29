import type { ComponentChildren, JSX } from 'preact';
import { Icon, type IconName } from './Icons';

/** A filter that is on or off. */
export function Pill({
  on,
  icon,
  title,
  opens,
  onClick,
  children,
}: {
  on: boolean;
  icon?: IconName;
  title?: string;
  /** It shows more filters instead of being one. */
  opens?: boolean;
  onClick: () => void;
  children: ComponentChildren;
}): JSX.Element {
  return (
    <button
      type="button"
      class="cp-pill"
      aria-pressed={opens ? undefined : on}
      aria-expanded={opens ? on : undefined}
      title={title}
      onClick={onClick}
    >
      {icon && <Icon name={icon} size={13} stroke={2.2} />}
      {children}
    </button>
  );
}

/** Filters of one kind, of which one or none is on. Pressing the one that is on takes it off. */
export function Pills<T extends string>({
  value,
  options,
  line,
  label,
  onChange,
}: {
  value: T | '';
  options: ReadonlyArray<{ value: T; label: string }>;
  /** As many as fit on the line they stand in, the one that is on always among them. */
  line?: boolean;
  label: string;
  onChange: (value: T | '') => void;
}): JSX.Element {
  return (
    <div class="cp-pills" data-line={line || undefined} role="group" aria-label={label}>
      {options.map((option) => (
        <Pill
          key={option.value}
          on={option.value === value}
          onClick={() => onChange(option.value === value ? '' : option.value)}
        >
          {option.label}
        </Pill>
      ))}
    </div>
  );
}
