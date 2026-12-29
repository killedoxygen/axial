import type { JSX } from 'preact';
import { useRef } from 'preact/hooks';
import { Button, Input, Notice, Ring } from '../ui/Atoms';
import { Popover } from '../ui/Popover';

/** Try on any player's skin by username. */
export function SkinFinder({
  username,
  busy,
  found,
  problem,
  onUsernameChange,
  onLookup,
}: {
  username: string;
  busy: boolean;
  /** The player asked for stands in the open door. */
  found: boolean;
  problem: string | null;
  onUsernameChange: (value: string) => void;
  onLookup: () => void;
}): JSX.Element {
  const field = useRef<HTMLDivElement>(null);
  return (
    <div ref={field} class="cp-skin-finder" role="search" aria-label="Find a player's skin">
      <Input
        lead
        value={username}
        onChange={onUsernameChange}
        onKeyDown={(event) => {
          if (event.key === 'Enter') onLookup();
        }}
        placeholder="Try on a player's skin by username"
        ariaLabel="Player username"
        icon="search"
        invalid={Boolean(problem)}
        trailing={
          busy ? (
            <Ring size={14} />
          ) : (
            username.trim() !== '' &&
            !found && (
              <Button variant="secondary" onClick={onLookup}>
                Find
              </Button>
            )
          )
        }
      />
      {problem && (
        <Popover anchor={field} passive onDismiss={() => {}} fit="anchor" class="cp-pop cp-skin-problem">
          <Notice tone="err" role="alert">
            <p>{problem}</p>
          </Notice>
        </Popover>
      )}
    </div>
  );
}
