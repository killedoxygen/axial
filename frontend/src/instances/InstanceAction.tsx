import type { JSX } from 'preact';
import { navigate } from '../app/route';
import { Button } from '../ui/Atoms';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { instanceActionOf } from './action';

/** A row's one action: play, or open the instance where what it needs instead is. */
export function InstanceAction({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const { kind, label, icon, title, disabled, run } = instanceActionOf(inst);
  const running = kind === 'stop';
  return (
    <Button
      size="sm"
      variant="ghost"
      icon={running ? undefined : icon}
      title={title}
      disabled={disabled && !running}
      onClick={(event) => {
        event.stopPropagation();
        if (kind === 'play') run();
        else navigate({ name: 'instance', id: inst.id });
      }}
    >
      {running ? 'Open' : label}
    </Button>
  );
}
