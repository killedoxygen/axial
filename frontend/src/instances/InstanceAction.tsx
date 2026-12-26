import type { JSX } from 'preact';
import { navigate } from '../app/route';
import { instanceInstallStatus } from '../install/status';
import { launchActionOf } from '../launch/action';
import { launchGame } from '../launch/controller';
import { launchSessions, launchState } from '../launch/state';
import { Button } from '../ui/Atoms';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

/** What an instance waits for before it can be played, or null when nothing of it is installing. */
export function pendingInstall(inst: EnrichedInstance): string | null {
  const install = instanceInstallStatus(inst);
  if (install.state === 'queued') return install.queuedItem?.title || install.label;
  // Just after an install the row is still as it was before it; it stays busy until it is re-read.
  return install.installing || (install.settling && inst.launch_action.primary_action === 'install')
    ? 'Installing'
    : null;
}

/** A row's one action: play, or open the instance where what it needs instead is. */
export function InstanceAction({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const session = launchSessions.value[inst.id];
  const pending = pendingInstall(inst);
  const action = launchActionOf(inst);
  const canPlay = action.primary_action === 'launch' && !session && !pending;
  const icons = { launch: 'play', install: 'download', wait: 'clock' } as const;
  return (
    <Button
      size="sm"
      variant="ghost"
      icon={
        instanceInstallStatus(inst).queuedItem
          ? 'clock'
          : pending
            ? 'download'
            : session
              ? undefined
              : icons[action.primary_action]
      }
      title={action.primary_action === 'wait' && !session ? action.label : undefined}
      disabled={pending !== null || (canPlay && launchState.value.status === 'preparing')}
      onClick={(event) => {
        event.stopPropagation();
        if (canPlay) void launchGame(inst.id);
        else navigate({ name: 'instance', id: inst.id });
      }}
    >
      {session
        ? 'Open'
        : (pending ?? { launch: 'Play', install: action.label, wait: 'Waiting' }[action.primary_action])}
    </Button>
  );
}
