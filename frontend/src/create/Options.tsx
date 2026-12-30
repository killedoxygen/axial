import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { FastStart, GameFields, useGameSummary } from '../launch/GameFields';
import { Chip } from '../ui/Atoms';
import { Reset } from '../ui/Field';
import { Icon } from '../ui/Icons';
import type { CreateForm } from './use-create-form';

/** What the game starts with. Closed, it reads out the values; most leave them as in Settings. */
export function Options({ options }: { options: CreateForm['options'] }): JSX.Element {
  const [open, setOpen] = useState(false);
  const { game, version, fastStart } = options;
  const summary = useGameSummary(game, version);
  return (
    <>
      <button
        type="button"
        class="cp-setting-name cp-cr-options"
        data-sound={open ? 'close' : 'open'}
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        Options
        <Icon name="chevron-right" size={13} stroke={2} />
      </button>
      <span class="cp-facts">
        {!open && summary.map((value) => <Chip key={value}>{value}</Chip>)}
        {open && !options.asInSettings && <Reset what="options" onReset={options.reset} />}
      </span>
      {open && (
        <GameFields own lines game={game} version={version} commit={options.set}>
          {fastStart !== null && <FastStart line on={fastStart} onChange={() => options.setFastStart(!fastStart)} />}
        </GameFields>
      )}
    </>
  );
}
