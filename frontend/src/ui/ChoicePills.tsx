import type { JSX } from 'preact';
import { useChoiceNavigation } from './use-choice-navigation';

export type ChoicePillOption<T extends string> = {
  value: T;
  label: string;
  note?: string;
  disabled?: boolean;
};

export function ChoicePills<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
  disabled,
}: {
  value: T;
  options: Array<ChoicePillOption<T>>;
  onChange: (v: T) => void;
  ariaLabel: string;
  disabled?: boolean;
}): JSX.Element {
  const { ref, buttonProps } = useChoiceNavigation(options, value, onChange, disabled);

  return (
    <div ref={ref} class="cp-pills" role="radiogroup" aria-label={ariaLabel}>
      {options.map((opt, index) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            role="radio"
            aria-checked={active}
            data-active={active}
            title={opt.note}
            {...buttonProps(index)}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}
