import type { JSX } from 'preact';
import { navigate } from '../app/route';
import { instanceInstallStatus } from '../install/status';
import { launchGame } from '../launch/controller';
import { launchSessions, launchState } from '../launch/state';
import { Button } from '../ui/Atoms';
import type { EnrichedInstance } from '../generated/EnrichedInstance';

/** What an instance waits for before it can be played, or null when nothing of it is installing. */
export function pendingInstall(inst: EnrichedInstance): string | null {
  const install = instanceInstallStatus(inst);
  if (install.state === 'queued') return install.queuedItem?.title || install.label;
  // Just after an install the row is still as it was before it; it stays busy until it is re-read.
  return install.installing || (install.settling && !inst.launch_action.launchable) ? 'Installing' : null;
}

/** A row's one action: play, or open the instance where what it needs instead is. */
export function InstanceAction({ inst }: { inst: EnrichedInstance }): JSX.Element {
  const session = launchSessions.value[inst.id];
  const pending = pendingInstall(inst);
  const action = inst.launch_action;
  const canPlay = action.primary_action === 'launch' && !session && !pending;
  const icons = {
    launch: session ? undefined : 'play',
    install: 'download',
    blocked: action.state_id === 'busy' ? 'clock' : 'alert',
  } as const;
  return (
    <Button
      size="sm"
      variant="ghost"
      icon={instanceInstallStatus(inst).queuedItem ? 'clock' : pending ? 'download' : icons[action.primary_action]}
      disabled={pending !== null || (canPlay && launchState.value.status === 'preparing')}
      title={action.primary_action === 'blocked' ? action.disabled_reason : undefined}
      onClick={(event) => {
        event.stopPropagation();
        if (canPlay) void launchGame(inst.id);
        else navigate({ name: 'instance', id: inst.id });
      }}
    >
      {session ? 'Open' : (pending ?? (canPlay ? 'Play' : action.label))}
    </Button>
  );
}
