import type { TargetedKeyboardEvent } from 'preact';
import { useRef } from 'preact/hooks';
import { Sound } from '../app/sound';

export function useChoiceNavigation<T extends string>(
  options: Array<{ value: T; disabled?: boolean }>,
  value: T,
  onChange: (value: T) => void,
  disabled = false,
) {
  const buttons = useRef<Array<HTMLButtonElement | null>>([]);
  const blocked = (index: number): boolean => disabled || Boolean(options[index]?.disabled);
  const active = options.findIndex((option) => option.value === value);
  const tabStop = active >= 0 && !blocked(active) ? active : options.findIndex((_, i) => !blocked(i));

  const step = (from: number, direction: 1 | -1): number => {
    for (let i = 1; i <= options.length; i++) {
      const index = (from + direction * i + options.length) % options.length;
      if (!blocked(index)) return index;
    }
    return -1;
  };

  const select = (index: number): void => {
    const option = options[index];
    if (!blocked(index) && option.value !== value) onChange(option.value);
  };

  const onKeyDown = (event: TargetedKeyboardEvent<HTMLButtonElement>, index: number): void => {
    let target: number;
    if (event.key === 'ArrowRight' || event.key === 'ArrowDown') target = step(index, 1);
    else if (event.key === 'ArrowLeft' || event.key === 'ArrowUp') target = step(index, -1);
    else if (event.key === 'Home') target = step(options.length - 1, 1);
    else if (event.key === 'End') target = step(0, -1);
    else return;

    event.preventDefault();
    if (target < 0) return;
    buttons.current[target]?.focus();
    Sound.ui('step');
    select(target);
  };

  return (index: number) => ({
    ref: (button: HTMLButtonElement | null) => void (buttons.current[index] = button),
    disabled: blocked(index),
    tabIndex: index === tabStop ? 0 : -1,
    onClick: () => select(index),
    onKeyDown: (event: TargetedKeyboardEvent<HTMLButtonElement>) => onKeyDown(event, index),
  });
}
