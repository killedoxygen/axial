import type { ComponentChildren, JSX } from 'preact';
import { Icon, type IconName } from './Icons';

/** A filter that is on or off. */
export function Pill({
  on,
  icon,
  title,
  opens,
  rest,
  onClick,
  children,
}: {
  on: boolean;
  icon?: IconName;
  title?: string;
  /** It shows more filters instead of being one. */
  opens?: boolean;
  /** One of many that waits out of sight. */
  rest?: boolean;
  onClick: () => void;
  children: ComponentChildren;
}): JSX.Element {
  return (
    <button
      type="button"
      class="cp-pill"
      data-sound="tab"
      aria-pressed={opens ? undefined : on}
      aria-expanded={opens ? on : undefined}
      data-rest={rest || undefined}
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
  few,
  label,
  onChange,
}: {
  value: T | '';
  options: ReadonlyArray<{ value: T; label: string }>;
  /** Only these, as many as fit on the line they stand in, the one that is on always among them. */
  few?: readonly T[];
  label: string;
  onChange: (value: T | '') => void;
}): JSX.Element {
  return (
    <div class="cp-pills" data-line={few ? true : undefined} role="group" aria-label={label}>
      {options.map((option) => (
        <Pill
          key={option.value}
          on={option.value === value}
          rest={few && !few.includes(option.value)}
          onClick={() => onChange(option.value === value ? '' : option.value)}
        >
          {option.label}
        </Pill>
      ))}
    </div>
  );
}
