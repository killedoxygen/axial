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
  size = 'md',
  full,
  ariaLabel,
  role = 'radiogroup',
  class: cls,
}: {
  options: Array<SegmentedOption<T>>;
  value: T;
  onChange: (v: T) => void;
  size?: 'sm' | 'md' | 'lg';
  full?: boolean;
  ariaLabel?: string;
  role?: 'radiogroup' | 'tablist';
  class?: string;
}): JSX.Element {
  const { ref, buttonProps } = useChoiceNavigation(options, value, onChange);

  const rootCls = ['cp-seg', size !== 'md' ? `cp-seg--${size}` : '', full ? 'cp-seg--full' : '', cls ?? '']
    .filter(Boolean)
    .join(' ');

  return (
    <div ref={ref} class={rootCls} role={role} aria-label={ariaLabel}>
      <span class="cp-thumb" aria-hidden="true" ref={(thumb) => glideThumb(thumb)} />
      {options.map((opt, index) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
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
