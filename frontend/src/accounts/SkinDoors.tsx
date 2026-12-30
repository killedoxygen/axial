import type { ComponentChildren, JSX } from 'preact';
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
/** The first door, which only holds a plus, never grows wider than this. */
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

const px = ({ left, width }: Place): JSX.CSSProperties => ({ left: `${PAGE_EDGE + left}px`, width: `${width}px` });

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
  /** The key of the skin in hand. */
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
  const places = placeDoors(width, height, doors.length + 1, openAt);
  const last = places[places.length - 1]!;

  // Doors slide when another one opens, comes or goes, not while the window changes its size.
  const row = [openKey, ...doors.map((door) => door.key)].join('\n');
  const [rest, setRest] = useState({ row, open: openKey });
  useEffect(() => {
    const timer = window.setTimeout(() => setRest({ row, open: openKey }), SLIDE_MS);
    return () => window.clearTimeout(timer);
  }, [row]);
  // The live figure stays with the door it stood behind until that is closed.
  const liveAt = doors.findIndex((door) => door.key === rest.open);
  const closing = liveAt >= 0 && liveAt + 1 !== openAt;

  // The open door always stands in the page as a whole, with the next one on either side in reach.
  const shown = width > 0;
  const arrived = useRef(false);
  useLayoutEffect(() => {
    if (!shown) return;
    const box = ref.current!;
    const { left, width: wide } = places[openAt]!;
    const beside = Math.max(0, Math.min((width - wide) / 2, places[openAt ? 0 : 1]!.width));
    const from = box.scrollLeft;
    box.scrollLeft = Math.min(left - beside, Math.max(left + wide + beside - width, from));
    const by = box.scrollLeft - from;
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
      data-sliding={rest.row !== row || undefined}
      onKeyDown={step}
    >
      {shown && (
        <div
          class="cp-doors-row"
          style={
            {
              width: `${last.left + last.width + 2 * PAGE_EDGE}px`,
              '--open': `${places[openAt]!.width}px`,
            } as JSX.CSSProperties
          }
        >
          <div
            class="cp-door-live"
            data-gone={liveAt < 0 || undefined}
            data-closing={closing || undefined}
            onContextMenu={menuOf(doors[liveAt])}
            style={
              {
                ...px(places[liveAt < 0 ? openAt : liveAt + 1]!),
                '--face': closing ? faceShift(places[liveAt + 1]!.width, height) : '0%',
              } as JSX.CSSProperties
            }
          >
            {figure(rest.open === openKey)}
          </div>
          <div class="cp-door cp-door--add" data-open={add.dropping || undefined} style={px(places[0]!)}>
            <button
              type="button"
              class="cp-door-face"
              aria-label="Add skin"
              title={places[0]!.width < NAMED ? 'Add skin' : undefined}
              disabled={add.disabled}
              onClick={add.onAdd}
            >
              <Icon name="plus" size={22} stroke={2} />
            </button>
            <div class="cp-door-title" data-unsaid={places[0]!.width < NAMED || undefined}>
              <strong>{add.dropping ? 'Drop to add' : 'Add skin'}</strong>
            </div>
          </div>
          {doors.map((door, index) => {
            const place = places[index + 1]!;
            const closed = index + 1 !== openAt && { '--face': faceShift(place.width, height) };
            return (
              <Door
                key={door.key}
                door={door}
                named={place.width >= NAMED}
                late={arrived.current}
                style={{ ...px(place), ...closed } as JSX.CSSProperties}
                room={index + 1 === openAt && room}
                live={index === liveAt}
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
}: {
  door: SkinDoor;
  /** Wide enough for its name while it is closed. */
  named: boolean;
  /** It joins a row that already stands. */
  late: boolean;
  style: JSX.CSSProperties;
  /** What it holds while it is the open one. */
  room: ComponentChildren;
  /** The live figure stands behind it. */
  live: boolean;
}): JSX.Element {
  const hue = useSkinHue(door.art.src, door.art.textureIdentity);
  const [came] = useState(late);
  const leaving = useLeave<HTMLDivElement>();
  const open = Boolean(room);
  return (
    <div
      ref={leaving}
      class="cp-door"
      data-open={open || undefined}
      data-live={live || undefined}
      data-plain={hue === null || undefined}
      data-came={came || undefined}
      style={{ ...style, '--door-h': (hue ?? 0).toFixed(1) } as JSX.CSSProperties}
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
