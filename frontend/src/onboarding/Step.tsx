import type { JSX } from 'preact';
import { Button } from '../ui/Atoms';
import { Icon } from '../ui/Icons';

export function Next({ label, disabled }: { label: string; disabled?: boolean }): JSX.Element {
  return (
    <Button
      type="submit"
      size="lg"
      sound={false}
      disabled={disabled}
      trailing={<Icon name="arrow-right" size={16} stroke={2.2} />}
    >
      {label}
    </Button>
  );
}

export function Back({ onClick }: { onClick: () => void }): JSX.Element {
  return (
    <div class="cp-ob-back">
      <Button variant="ghost" icon="arrow-left" onClick={onClick}>
        Back
      </Button>
    </div>
  );
}
