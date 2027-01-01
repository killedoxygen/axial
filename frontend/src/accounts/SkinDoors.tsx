import type { ComponentChildren, CSSProperties, JSX } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Ring, Status } from '../ui/Atoms';
import { openContextMenu, type ContextMenuItem } from '../ui/ContextMenu';
import { Icon } from '../ui/Icons';
import { glideTiming, reduced } from '../ui/motion';
import { useLeave } from '../ui/use-leave';
import { SkinSnapshotImg } from './SkinSnapshotImg';
import { useSkinHue } from './skin-hue';
import type { SkinSnapshotInput } from './skin-snapshot';

export interface SkinDoor {
  key: string;
  name: string;
  worn?: boolean;
  queued?: boolean;
  disabled?: boolean;
  menuItems?: ContextMenuItem[];
  art: Omit<SkinSnapshotInput, 'textureIdentity'> & { textureIdentity: string };
  onOpen: () => void;
}

/** What a door leaves of its height to the figure, and how wide that is by its height. */
const FIGURE = { around: 128, ratio: 0.53 };
/** How wide the open door is by its height, and a closed one, which shows the face from eye to eye, by its figure's. */
const OPEN = { least: 270, share: 0.6 };
const CLOSED = { least: 58, share: 0.19 };
const PLUS = 104;
/** From here on a closed door can say its name. */
const NAMED = 80;
/** `--t-size`: how long the doors slide. */
const SLIDE_MS = 420;
/** The row runs on under the page's padding, to the panel's edge. */
const PAGE_EDGE = 24;

interface Place {
  left: number;
  width: number;
}

/** A right click on a skin opens its menu. */
const menuOf = (door?: SkinDoor): ((event: MouseEvent) => void) | undefined =>
  door?.menuItems?.length ? (event) => openContextMenu(event, door.menuItems!) : undefined;

/** Where the doors stand, the one at `open` wide: always one row, which fills the page or runs on past its edge. */
function placeDoors(width: number, height: number, count: number, open: number): Place[] {
  const gap = width > 1800 ? 12 : 8;
  const wide = Math.min(width, Math.max(OPEN.least, height * OPEN.share));
  const least = Math.max(CLOSED.least, (height - FIGURE.around) * CLOSED.share);
  const plus = Math.min(PLUS, least);
  const closed = Math.max(least, (width - plus - wide) / (count - 2) - gap);
  let left = 0;
  return Array.from({ length: count }, (_, index) => {
    const place = { left, width: index === open ? wide : index === 0 ? plus : closed };
    left += place.width + gap;
    return place;
  });
}

/** How far the face is from the middle of the figure's picture, in percent of the picture. */
const FACE = 5.8;

/** A door too narrow for the whole figure shows the face in its middle, not the body. */
function faceShift(width: number, height: number): string {
  const figure = (height - FIGURE.around) * FIGURE.ratio;
  return `${(FACE * Math.min(1, Math.max(0, (1 - width / figure) * 3))).toFixed(1)}%`;
}

/** The doors with those that have gone, each still in front of the one it stood before. */
function withGone(before: SkinDoor[], now: SkinDoor[]): SkinDoor[] {
  const row = [...now];
  for (let index = before.length - 1; index >= 0; index -= 1) {
    const door = before[index]!;
    if (row.some(({ key }) => key === door.key)) continue;
    const next = row.findIndex(({ key }) => key === before[index + 1]?.key);
    row.splice(next < 0 ? row.length : next, 0, door);
  }
  return row;
}

const px = ({ left, width }: Place): CSSProperties => ({ left: `${PAGE_EDGE + left}px`, width: `${width}px` });

/**
 * Every skin is a door in the colour of its clothes with its figure behind it, all in one row that starts with the way
 * to add one. One door stands open and holds what can be done with its skin; pressing another slides that one open
 * instead. What belongs to a skin stays in its door and moves with it. A PNG held over the page opens the first door.
 */
export function SkinDoors({
  doors,
  open,
  add,
  room,
  figure,
}: {
  doors: SkinDoor[];
  open: string;
  add: { disabled: boolean; dropping: boolean; onAdd: () => void };
  /** What the open door holds besides its figure and name. */
  room: ComponentChildren;
  /** The live figure, which stands behind one door at a time: the open one, or for a moment still the one before. */
  figure: (stands: boolean) => ComponentChildren;
}): JSX.Element {
  const ref = useRef<HTMLDivElement>(null);
  const [{ width, height }, setSize] = useState({ width: 0, height: 0 });
  useLayoutEffect(() => {
    const box = ref.current!;
    const measure = (): void => setSize({ width: box.clientWidth - 2 * PAGE_EDGE, height: box.clientHeight });
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(box);
    return () => observer.disconnect();
  }, []);

  const openDoor = Math.max(
    0,
    doors.findIndex((door) => door.key === open),
  );
  const openAt = add.dropping ? 0 : openDoor + 1;
  const openKey = add.dropping ? '' : doors[openDoor]!.key;
  const standing = placeDoors(width, height, doors.length + 1, openAt);
  const plusPlace = standing[0]!;
  const openPlace = standing[openAt]!;
  const last = standing[standing.length - 1]!;

  // Doors slide when another one opens, comes or goes, not while the window changes its size.
  const row = [openKey, ...doors.map((door) => door.key)].join('\n');
  const turn = useRef({ row, count: 0 });
  if (turn.current.row !== row) turn.current = { row, count: turn.current.count + 1 };
  const { count } = turn.current;
  const [rest, setRest] = useState({ count, open: openKey });
  useEffect(() => {
    const timer = window.setTimeout(() => setRest({ count, open: openKey }), SLIDE_MS);
    return () => window.clearTimeout(timer);
  }, [count]);
  // A door that goes shuts to nothing where it stood, and only then is it gone.
  const sliding = rest.count !== count;
  const stood = useRef(doors);
  stood.current = sliding ? withGone(stood.current, doors) : doors;
  const places = new Map<string, Place>();
  let next: Place = { left: last.left + last.width, width: 0 };
  for (const { key } of [...stood.current].reverse()) {
    const index = doors.findIndex((door) => door.key === key);
    next = index < 0 ? { left: next.left, width: 0 } : standing[index + 1]!;
    places.set(key, next);
  }
  // The live figure stays with the door it stood behind until that is closed.
  const live = stood.current.find((door) => door.key === rest.open);
  const livePlace = live ? places.get(live.key)! : openPlace;
  const closing = live !== undefined && live.key !== openKey;

  // The open door always stands in the page as a whole, with the next one on either side in reach.
  const shown = width > 0;
  const arrived = useRef(false);
  const scrolled = useRef(0);
  useLayoutEffect(() => {
    if (!shown) return;
    const box = ref.current!;
    const { left, width: wide } = openPlace;
    const beside = Math.max(0, Math.min((width - wide) / 2, standing[openAt ? 0 : 1]!.width));
    // A row that got shorter may have moved already.
    const from = scrolled.current;
    box.scrollLeft = Math.min(left - beside, Math.max(left + wide + beside - width, from));
    scrolled.current = box.scrollLeft;
    const by = scrolled.current - from;
    if (by && arrived.current && !reduced()) {
      // Added to what is still moving, so that a second press carries on from there.
      box.firstElementChild!.animate([{ translate: `${by}px` }, { translate: '0px' }], {
        ...glideTiming('--t-size'),
        composite: 'add',
      });
    }
    arrived.current = true;
  }, [row, shown]);

  // A wheel that only turns one way moves the row too.
  useEffect(() => {
    const box = ref.current!;
    const turn = (event: WheelEvent): void => {
      if (Math.abs(event.deltaY) <= Math.abs(event.deltaX) || event.ctrlKey) return;
      event.preventDefault();
      box.scrollLeft += event.deltaMode === WheelEvent.DOM_DELTA_LINE ? event.deltaY * 32 : event.deltaY;
    };
    box.addEventListener('wheel', turn, { passive: false });
    return () => box.removeEventListener('wheel', turn);
  }, []);

  const step = (event: KeyboardEvent): void => {
    const by = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
    const from = (event.target as HTMLElement).closest('.cp-door-face');
    if (!by || !from) return;
    const faces = [...ref.current!.querySelectorAll<HTMLButtonElement>('.cp-door-face')];
    const next = faces[faces.indexOf(from as HTMLButtonElement) + by];
    if (!next) return;
    event.preventDefault();
    next.focus({ preventScroll: true });
    if (next !== faces[0]) next.click();
  };

  return (
    <div
      ref={ref}
      class="cp-doors"
      role="group"
      aria-label="Skins"
      data-sliding={sliding || undefined}
      onKeyDown={step}
      onScroll={(event) => {
        scrolled.current = event.currentTarget.scrollLeft;
      }}
    >
      {shown && (
        <div
          class="cp-doors-row"
          style={
            {
              width: `${last.left + last.width + 2 * PAGE_EDGE}px`,
              '--open': `${openPlace.width}px`,
            } as CSSProperties
          }
        >
          <div
            class="cp-door-live"
            data-gone={!live || undefined}
            data-closing={closing || undefined}
            onContextMenu={menuOf(live)}
            style={{ ...px(livePlace), '--face': closing ? faceShift(livePlace.width, height) : '0%' } as CSSProperties}
          >
            {figure(rest.open === openKey)}
          </div>
          <div class="cp-door cp-door--add" data-open={add.dropping || undefined} style={px(plusPlace)}>
            <button
              type="button"
              class="cp-door-face"
              aria-label="Add skin"
              title={plusPlace.width < NAMED ? 'Add skin' : undefined}
              disabled={add.disabled}
              onClick={add.onAdd}
            >
              <Icon name="plus" size={22} stroke={2} />
            </button>
            <div class="cp-door-title" data-unsaid={plusPlace.width < NAMED || undefined}>
              <strong>{add.dropping ? 'Drop to add' : 'Add skin'}</strong>
            </div>
          </div>
          {stood.current.map((door) => {
            const place = places.get(door.key)!;
            const open = door.key === openKey;
            const closed = !open && { '--face': faceShift(place.width, height) };
            return (
              <Door
                key={door.key}
                door={door}
                named={place.width >= NAMED}
                late={arrived.current}
                style={{ ...px(place), ...closed } as CSSProperties}
                room={open && room}
                live={door === live}
                gone={place.width === 0}
              />
            );
          })}
        </div>
      )}
    </div>
  );
}

function Door({
  door,
  named,
  late,
  style,
  room,
  live,
  gone,
}: {
  door: SkinDoor;
  /** Wide enough for its name while it is closed. */
  named: boolean;
  /** It joins a row that already stands, so it opens from nothing. */
  late: boolean;
  style: CSSProperties;
  /** What it holds while it is the open one. */
  room: ComponentChildren;
  /** The live figure stands behind it. */
  live: boolean;
  gone: boolean;
}): JSX.Element {
  const hue = useSkinHue(door.art.src, door.art.textureIdentity);
  const open = Boolean(room);
  const ref = useRef<HTMLDivElement>(null);
  const shut = useRef(late);
  useLayoutEffect(() => {
    if (!shut.current) return;
    shut.current = false;
    void ref.current!.offsetWidth;
    ref.current!.style.width = style.width as string;
  }, []);
  return (
    <div
      ref={ref}
      class="cp-door"
      data-open={open || undefined}
      data-live={live || undefined}
      data-plain={hue === null || undefined}
      inert={gone}
      style={{ ...style, ...(shut.current && { width: '0' }), '--door-h': (hue ?? 0).toFixed(1) } as CSSProperties}
      onContextMenu={menuOf(door)}
    >
      <button
        type="button"
        class="cp-door-face"
        data-sound="flip"
        aria-expanded={open}
        aria-label={door.name}
        title={open || named ? undefined : door.name}
        disabled={door.disabled}
        onClick={() => {
          if (!open) door.onOpen();
        }}
      >
        <SkinSnapshotImg {...door.art} alt="" />
        {door.queued ? (
          <span class="cp-door-mark" data-queued title="Queued for the next launch">
            <Ring size={12} />
          </span>
        ) : (
          door.worn && (
            <span class="cp-door-mark" title="Wearing">
              <Icon name="check" size={13} stroke={3} />
            </span>
          )
        )}
      </button>
      <div class="cp-door-title" data-unsaid={(!open && !named) || undefined}>
        <strong title={open ? door.name : undefined}>{door.name}</strong>
        {open && door.queued && <Status tone="mute">Queued</Status>}
      </div>
      {open && <Room>{room}</Room>}
    </div>
  );
}

function Room({ children }: { children: ComponentChildren }): JSX.Element {
  const leaving = useLeave<HTMLDivElement>();
  return (
    <div ref={leaving} class="cp-door-room">
      {children}
    </div>
  );
}
