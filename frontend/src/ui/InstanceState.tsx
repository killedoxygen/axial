import type { JSX } from 'preact';
import { pendingInstall } from '../instances/action';
import { launchSessionActivityLabel, launchSessionIsPlaying } from '../launch/presenters';
import { launchSessions } from '../launch/state';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { SessionSnapshot } from '../generated/SessionSnapshot';
import { Chip } from './Atoms';

/** What a game runs on: its loader and its Minecraft version. */
export function VersionChips({
  loader,
  minecraft,
}: {
  loader?: string | null;
  minecraft?: string | null;
}): JSX.Element {
  return (
    <>
      {loader && <Chip>{loader}</Chip>}
      {minecraft && <Chip>{minecraft}</Chip>}
    </>
  );
}

/** What an instance is, as every card, page and list says it. */
export function InstanceFacts({ inst }: { inst: Pick<EnrichedInstance, 'version_display'> }): JSX.Element {
  return <VersionChips loader={inst.version_display.loader_label} minecraft={inst.version_display.minecraft_label} />;
}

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
