import type { ComponentChildren, JSX } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { Fact } from '../ui/Atoms';
import { Icon } from '../ui/Icons';
import { Popover } from '../ui/Popover';
import { capeFileUrl } from './api';
import { NO_CAPE_VALUE } from './types';
import { type MinecraftCape } from '../generated/MinecraftCape';

const isActive = (cape: MinecraftCape): boolean => cape.state.toLowerCase() === 'active';

/** The capes this Minecraft profile owns, each as its own cloth, the active one first; then none. */
export function CapePicker({
  capes,
  value,
  busy = false,
  locked,
  most = Infinity,
  onChange,
}: {
  capes: MinecraftCape[];
  value: string;
  busy?: boolean;
  /** Why the cape cannot be changed right now. */
  locked?: string;
  /** How many are shown at once; the rest go behind "+N". The chosen one always has a place. */
  most?: number;
  onChange: (value: string) => void;
}): JSX.Element {
  const [open, setOpen] = useState(false);
  const more = useRef<HTMLDivElement>(null);
  const sorted = [...capes].sort(
    (left, right) => Number(isActive(right)) - Number(isActive(left)) || left.id.localeCompare(right.id),
  );
  const chosen = sorted.find((cape) => cape.id === value);
  let places = sorted.length > most ? most - 1 : sorted.length;
  if (chosen && sorted.indexOf(chosen) >= places) places -= 1;
  const shown = sorted.filter((cape, index) => index < places || cape === chosen);

  const cloth = (id: string, name: string, picture: ComponentChildren): JSX.Element => (
    <button
      key={id}
      type="button"
      class="cp-cape"
      data-sound="choose"
      role="radio"
      aria-checked={value === id}
      aria-label={name}
      title={locked ?? name}
      disabled={busy || Boolean(locked)}
      onClick={() => onChange(id)}
    >
      {picture}
    </button>
  );
  const capeCloth = (cape: MinecraftCape): JSX.Element =>
    cloth(
      cape.id,
      `Cape ${sorted.indexOf(cape) + 1}`,
      <img src={capeFileUrl(cape)} alt="" decoding="sync" draggable={false} />,
    );

  return (
    <div class="cp-capes" role="radiogroup" aria-label="Capes" aria-busy={busy || undefined}>
      {shown.map(capeCloth)}
      {shown.length < sorted.length && (
        <div ref={more} class="cp-capes-more">
          <button type="button" class="cp-cape" aria-expanded={open} title="More capes" onClick={() => setOpen(!open)}>
            +{sorted.length - shown.length}
          </button>
          {open && (
            <Popover anchor={more} side="right" onDismiss={() => setOpen(false)} class="cp-pop cp-capes-pop">
              <div class="cp-capes" role="radiogroup" aria-label="More capes" onClick={() => setOpen(false)}>
                {sorted.filter((cape) => !shown.includes(cape)).map(capeCloth)}
              </div>
            </Popover>
          )}
        </div>
      )}
      {cloth(NO_CAPE_VALUE, 'No cape', <Icon name="x" size={14} />)}
      {value !== NO_CAPE_VALUE && !chosen && <Fact>The saved cape is not on this profile</Fact>}
    </div>
  );
}
