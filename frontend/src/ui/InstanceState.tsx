import type { JSX } from 'preact';
import { pendingInstall } from '../instances/action';
import { launchSessionActivityLabel, launchSessionIsPlaying } from '../launch/presenters';
import { launchSessions } from '../launch/state';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { SessionSnapshot } from '../generated/SessionSnapshot';
import { Chip } from './Atoms';

/** What a launched instance is doing right now. */
export function SessionChip({ session }: { session: SessionSnapshot }): JSX.Element {
  return (
    <Chip tone="accent" icon={launchSessionIsPlaying(session) ? 'play' : 'clock'}>
      {launchSessionActivityLabel(session)}
    </Chip>
  );
}

/** What is going on with an instance, or null while nothing is. */
export function instanceState(inst: EnrichedInstance): JSX.Element | null {
  const session = launchSessions.value[inst.id];
  if (session) return <SessionChip session={session} />;
  const pending = pendingInstall(inst);
  return pending ? (
    <Chip tone="accent" icon={pending === 'Queued' ? 'clock' : 'download'}>
      {pending}
    </Chip>
  ) : null;
}
