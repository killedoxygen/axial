import type { JSX, RefObject } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Icon } from '../ui/Icons';
import { glideTiming } from '../ui/motion';
import { playCue } from './feedback';
import { PlayerHeadPreview } from '../ui/PlayerHeadPreview';
import { readPortrait, type Pixel } from './portrait';
import type { Identity, Look } from './use-identity';

export function Face({ identity }: { identity: Identity }): JSX.Element {
  const { player, match } = identity;
  const src = player.src;
  const matched = match?.src === src ? match.pixels : null;
  const [pixels, setPixels] = useState<Pixel[] | null>();
  useLayoutEffect(() => {
    if (matched) {
      setPixels(matched);
      return;
    }
    let current = true;
    void readPortrait(src).then(
      (next) => {
        if (current) setPixels(next);
      },
      () => {
        if (current) setPixels(null);
      },
    );
    return () => {
      current = false;
    };
  }, [src, matched]);

  return (
    <div class="cp-ob-pixels" aria-hidden="true">
      {pixels === null ? (
        <PlayerHeadPreview textureSrc={src} size="100%" radius={0} />
      ) : (
        pixels?.map((pixel, i) => {
          const x = i % 8;
          const y = Math.floor(i / 8);
          const distance = Math.hypot(Math.min(Math.abs(x - 2), Math.abs(x - 5)), y - 4);
          return (
            <span
              key={i}
              style={{
                '--wave': x + y,
                '--distance': distance,
                '--tone': pixel.tone,
                backgroundColor: pixel.color,
              }}
            />
          );
        })
      )}
    </div>
  );
}

// The board opens from the selected cell. A matched skin outside the nine uses the whole board.
function unfold(board: HTMLElement, avatar: HTMLElement, open: boolean): void {
  if (!board.animate || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const from = avatar.getBoundingClientRect();
  const grid = board.getBoundingClientRect();
  const selected = board.querySelector<HTMLElement>('[aria-pressed="true"]');
  const cell = selected?.getBoundingClientRect() ?? grid;
  if (!cell.width) return;
  const x = cell.left - grid.left;
  const y = cell.top - grid.top;
  const dx = from.left + from.width / 2 - cell.left - cell.width / 2;
  const dy = from.top + from.height / 2 - cell.top - cell.height / 2;
  const origin = `${x + cell.width / 2}px ${y + cell.height / 2}px`;
  const inset = `${y}px ${grid.right - cell.right}px ${grid.bottom - cell.bottom}px ${x}px`;
  const frames = [
    {
      transformOrigin: origin,
      transform: `translate(${dx}px,${dy}px) scale(${from.width / cell.width})`,
      clipPath: `inset(${inset} round ${cell.width * 0.27}px)`,
      visibility: 'visible',
    },
    { transformOrigin: origin, transform: 'none', clipPath: 'inset(0 round var(--hold-xl))', visibility: 'visible' },
  ];
  board.animate(open ? frames : frames.reverse(), glideTiming('--t-size'));
}

export function Skins({
  identity,
  open,
  avatar,
  onClose,
}: {
  identity: Identity;
  open: boolean;
  avatar: RefObject<HTMLButtonElement>;
  onClose: (picked: boolean) => void;
}): JSX.Element {
  const { looks, look, match } = identity;
  const picker = useRef<HTMLDivElement>(null);
  const board = useRef<HTMLDivElement>(null);
  const previous = useRef(open);
  useLayoutEffect(() => {
    if (previous.current === open) return;
    previous.current = open;
    const grid = board.current;
    if (grid && avatar.current) {
      for (const animation of grid.getAnimations()) animation.cancel();
      unfold(grid, avatar.current, open);
    }
    if (open) picker.current?.querySelector<HTMLButtonElement>('[aria-pressed="true"]')?.focus({ preventScroll: true });
  }, [open, avatar]);

  const pick = (item: Look): void => {
    identity.setLook(item.id);
    playCue('skin');
    onClose(true);
  };

  return (
    <div
      class="cp-ob-picker"
      role="group"
      aria-label="Choose a skin"
      inert={!open}
      ref={picker}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.preventDefault();
          onClose(false);
          return;
        }
        const offset = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -3, ArrowDown: 3 }[e.key];
        if (!offset) return;
        const buttons = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('.cp-ob-look'));
        const at = buttons.indexOf(e.target as HTMLButtonElement);
        if (at < 0 && e.key !== 'ArrowUp') return;
        e.preventDefault();
        if (at >= buttons.length - 3 && e.key === 'ArrowDown' && match) {
          e.currentTarget.querySelector<HTMLButtonElement>('.cp-ob-match')?.focus();
        } else {
          buttons[at < 0 ? buttons.length - 2 : (at + offset + buttons.length) % buttons.length]?.focus();
        }
      }}
    >
      <div class="cp-ob-skins" ref={board}>
        {looks.map((item) => (
          <button
            type="button"
            key={item.id}
            class="cp-ob-look"
            aria-label={item.name}
            aria-pressed={look === item}
            data-sound-silent="true"
            onPointerMove={(event) => {
              const focused = picker.current?.querySelector('.cp-ob-look:focus-visible');
              if (focused && focused !== event.currentTarget) event.currentTarget.focus({ preventScroll: true });
            }}
            onClick={() => pick(item)}
          >
            <PlayerHeadPreview textureSrc={item.src} size="100%" radius={0} />
            <span class="cp-btn">
              {look === item && <Icon name="check" stroke={2.5} />}
              {look === item ? item.name : `Use ${item.name}`}
            </span>
          </button>
        ))}
      </div>
      <div class="cp-ob-skin-actions">
        {match && (
          <button
            type="button"
            class="cp-btn cp-ob-match"
            aria-pressed={look === match}
            data-sound-silent="true"
            onClick={() => pick(match)}
          >
            <PlayerHeadPreview textureSrc={match.src} size={24} radius={7} />
            <span>{look === match ? match.name : `Use ${match.name}`}</span>
            {look === match && <Icon name="check" />}
          </button>
        )}
        <button type="button" class="cp-ibtn" aria-label="Close skin picker" onClick={() => onClose(false)}>
          <Icon name="x" />
        </button>
      </div>
    </div>
  );
}
