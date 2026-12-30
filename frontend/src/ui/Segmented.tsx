import type { JSX } from 'preact';
import { Icon, type IconName } from './Icons';
import { glideThumb } from './motion';
import { useChoiceNavigation } from './use-choice-navigation';

export type SegmentedOption<T extends string> = {
  value: T;
  label: string;
  icon?: IconName;
  disabled?: boolean;
  title?: string;
};

const ITEM_ROLE = { radiogroup: 'radio', tablist: 'tab' } as const;

export function Segmented<T extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  role = 'radiogroup',
}: {
  options: Array<SegmentedOption<T>>;
  value: T;
  onChange: (v: T) => void;
  ariaLabel?: string;
  /** `tablist` where it changes what is under it. */
  role?: 'radiogroup' | 'tablist';
}): JSX.Element {
  const buttonProps = useChoiceNavigation(options, value, onChange);

  return (
    <div class="cp-seg" role={role} aria-label={ariaLabel}>
      <span class="cp-thumb" aria-hidden="true" ref={(thumb) => glideThumb(thumb)} />
      {options.map((opt, index) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            data-sound="tab"
            role={ITEM_ROLE[role]}
            aria-checked={role === 'radiogroup' ? active : undefined}
            aria-selected={role === 'tablist' ? active : undefined}
            data-active={active}
            title={opt.title}
            {...buttonProps(index)}
          >
            {opt.icon && <Icon name={opt.icon} size={15} />}
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}
