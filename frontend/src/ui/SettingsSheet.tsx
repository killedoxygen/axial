import { isValidElement, type ComponentChildren, type JSX } from 'preact';
import { Chip, Toggle } from './Atoms';
import { Icon } from './Icons';
import { useChoiceNavigation } from './use-choice-navigation';

/** A page of settings: one stack of blocks on the page's left edge. */
export function SettingsSection({ title, children }: { title?: string; children: ComponentChildren }): JSX.Element {
  return (
    <section class="cp-form" aria-label={title}>
      {children}
    </section>
  );
}

/**
 * One setting: its name and the app's line about it, then its control underneath. A switch leads its block with
 * the name beside it.
 */
export function SettingRow({
  title,
  description,
  control,
  children,
  aside,
}: {
  title: string;
  description?: ComponentChildren;
  control?: ComponentChildren;
  children?: ComponentChildren;
  aside?: ComponentChildren;
}): JSX.Element {
  const isSwitch = isValidElement(control) && control.type === Toggle;
  const head = (
    <div class="cp-setting-head">
      <div class="cp-setting-name">
        <h2>{title}</h2>
        {aside}
      </div>
      {description && <p>{description}</p>}
    </div>
  );
  if (isSwitch) {
    return (
      <div class="cp-setting cp-setting--switch">
        {control}
        {head}
      </div>
    );
  }
  return (
    <div class="cp-setting">
      {head}
      {control && <div class="cp-setting-control">{control}</div>}
      {children}
    </div>
  );
}

export function OverrideChip({ onReset, label = 'Overridden' }: { onReset: () => void; label?: string }): JSX.Element {
  return (
    <span class="cp-override">
      <Chip>{label}</Chip>
      <button type="button" class="cp-override-reset" onClick={onReset}>
        Reset
      </button>
    </span>
  );
}

export type OptionTile<T extends string> = { value: T; label: string; note?: string; disabled?: boolean };

function Mark(): JSX.Element {
  return (
    <span class="cp-check cp-choice-mark" data-selected="true" aria-hidden="true">
      <Icon name="check" size={11} stroke={3} />
    </span>
  );
}

/** A few exclusive choices drawn as tiles across the page: each its name and the app's note on it. */
export function OptionTiles<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
  disabled,
}: {
  value: T;
  options: Array<OptionTile<T>>;
  onChange: (value: T) => void;
  ariaLabel: string;
  disabled?: boolean;
}): JSX.Element {
  const { ref, buttonProps } = useChoiceNavigation(options, value, onChange, disabled);
  return (
    <div ref={ref} class="cp-options" data-count={options.length} role="radiogroup" aria-label={ariaLabel}>
      {options.map((option, index) => {
        const active = option.value === value;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            class="cp-option"
            aria-checked={active}
            {...buttonProps(index)}
          >
            <strong>{option.label}</strong>
            {option.note && <span>{option.note}</span>}
            {active && <Mark />}
          </button>
        );
      })}
    </div>
  );
}

export type ThemeTile<T extends string> = { value: T; label: string; disabledReason?: string };

/** Theme choices: a small drawing of the shell in each theme's colours, its name under it. */
export function ThemeTiles<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
}: {
  value: T;
  options: Array<ThemeTile<T>>;
  onChange: (value: T) => void;
  ariaLabel: string;
}): JSX.Element {
  const { ref, buttonProps } = useChoiceNavigation(
    options.map((option) => ({ value: option.value, disabled: Boolean(option.disabledReason) })),
    value,
    onChange,
  );
  return (
    <div ref={ref} class="cp-themes" role="radiogroup" aria-label={ariaLabel}>
      {options.map((option, index) => {
        const active = option.value === value;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            class="cp-theme"
            aria-checked={active}
            {...buttonProps(index)}
          >
            <span class="cp-theme-art" data-theme={option.value} aria-hidden="true">
              <i>
                <b />
                <b />
                <b />
              </i>
              <i>
                <b />
                <b />
                <b />
              </i>
              {active && <Mark />}
            </span>
            <span class="cp-theme-name">
              {option.label}
              {option.disabledReason && <Chip>{option.disabledReason}</Chip>}
            </span>
          </button>
        );
      })}
    </div>
  );
}
