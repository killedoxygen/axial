import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { FastStart, GameFields } from '../launch/GameFields';
import { Fact } from '../ui/Atoms';
import { Icon } from '../ui/Icons';
import type { CreateForm } from './use-create-form';

/** What the game starts with. Most leave it as in Settings, so it stays closed until it is asked for. */
export function Options({ options }: { options: CreateForm['options'] }): JSX.Element {
  const [open, setOpen] = useState(false);
  const { fastStart } = options;
  return (
    <>
      <button type="button" class="cp-cr-options" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="chevron-right" size={13} stroke={2} />
        Game settings
        {!open && <Fact>{options.asInSettings ? 'As in Settings' : 'Changed'}</Fact>}
      </button>
      {open && (
        <GameFields own game={options.game} version={options.version} commit={options.set}>
          {fastStart !== null && <FastStart on={fastStart} onChange={() => options.setFastStart(!fastStart)} />}
        </GameFields>
      )}
    </>
  );
}
