import { receiveSkins } from '../accounts/wardrobe-state';
import { receiveActivity } from '../activity/state';
import { receiveImport } from '../import/state';
import { receiveInstalls } from '../install/queue';
import { receiveLibrary } from '../instances/state';
import { receiveSessions } from '../launch/controller';
import { followEvents } from '../platform/events';
import { receiveUpdate } from '../update/updater';
import type { Change } from '../generated/Change';

type Part = Change['part'];

/** Everything that changes by itself arrives here, each part whole, and goes to the feature that owns it. */
const receive: { [P in Part]: (value: Extract<Change, { part: P }>['value']) => void } = {
  installs: receiveInstalls,
  library: receiveLibrary,
  sessions: receiveSessions,
  activity: receiveActivity,
  skins: receiveSkins,
  update: receiveUpdate,
  import: receiveImport,
};

/** What the first frame shows. */
const missing = new Set<Part>(['installs', 'library', 'sessions']);
let known: Promise<void> | null = null;

/** Resolves once the launcher's state is known, and keeps it up to date from then on. */
export function followChanges(): Promise<void> {
  known ??= new Promise((resolve) => {
    followEvents<Change>('/events', ({ part, value }) => {
      (receive[part] as (value: unknown) => void)(value);
      if (missing.delete(part) && missing.size === 0) resolve();
    });
  });
  return known;
}
