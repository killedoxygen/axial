import type { JSX } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { navigate, route } from '../app/route';
import { LoaderLogo } from '../create/loader-logos';
import { PlayClock } from '../launch/PlayClock';
import { Button, Chip } from '../ui/Atoms';
import { Face } from '../ui/Face';
import { InstanceTile } from '../ui/InstanceVisual';
import { Popover } from '../ui/Popover';
import { Item } from '../ui/Item';
import { LOOKS, ongoing, type Ongoing } from './ongoing';

/** What is mostly over in no time, and then never shows. */
const isBrief = ({ state }: Ongoing): boolean => state === 'ahead' || state === 'stopping';
const SHOWS_AFTER_MS = 700;
const TELLS_FOR_MS = 4000;
/** The pill with the face alone, as `status-indicator.css` has it. */
const FACE_WIDTH = 34;
/** The front of the water, one wave longer than it can be seen at both ends. */
const WAVE = `M0 0H4.5${'c3 5 3 9 0 14s-3 9 0 14'.repeat(3)}H0Z`;

/** Whether something has been going on for long enough to be worth a word. */
function useLasting(key: string | undefined): boolean {
  const [lasting, setLasting] = useState<string>();
  useEffect(() => {
    if (!key) return undefined;
    const timer = window.setTimeout(() => setLasting(key), SHOWS_AFTER_MS);
    return () => window.clearTimeout(timer);
  }, [key]);
  return key !== undefined && lasting === key;
}

const beatOf = (item: Ongoing): string => `${item.key} ${item.state}`;

/** What has just begun, changed its state or got through, for as long as it is told. How far it is, is no news. */
function useNews(items: Ongoing[]): Ongoing | undefined {
  const [news, setNews] = useState<{ beat: string; through?: Ongoing }>();
  const before = useRef<Ongoing[]>([]);
  useEffect(() => {
    const had = before.current;
    before.current = items;
    const fresh = items.find((item) => !had.some((one) => beatOf(one) === beatOf(item)));
    if (fresh) return setNews({ beat: beatOf(fresh) });
    const through = had.find((one) => one.outcome && !items.some((item) => item.key === one.key));
    if (through?.outcome)
      setNews({
        beat: beatOf(through),
        through: {
          ...through,
          state: 'done',
          tone: 'ok',
          label: through.outcome,
          line: through.outcome,
          progress: undefined,
        },
      });
  });
  useEffect(() => {
    if (!news) return undefined;
    const timer = window.setTimeout(() => setNews(undefined), TELLS_FOR_MS);
    return () => window.clearTimeout(timer);
  }, [news]);
  return news && (news.through ?? items.find((item) => beatOf(item) === news.beat));
}

function Row({ item, onOpen }: { item: Ongoing; onOpen: () => void }): JSX.Element {
  return (
    <button
      type="button"
      class="cp-row"
      onClick={() => {
        onOpen();
        item.open();
      }}
    >
      <Item
        art={item.inst ? <InstanceTile inst={item.inst} /> : <Face tone={item.tone} look={LOOKS[item.state]} />}
        title={item.title}
        wrap={item.tone === 'err' || item.tone === 'warn'}
        line={
          item.since ? (
            <>
              {item.line} <PlayClock since={item.since} />
            </>
          ) : (
            item.line
          )
        }
      />
    </button>
  );
}

/**
 * The axolotl that lives in the top bar. It sleeps while Axial does nothing. When something begins, or changes its
 * state, the pill grows to say so, draws back to the face, and the face goes on with it until it ends. Water rises
 * through it as something gets done. Pressing it lists everything at once.
 */
export function StatusIndicator(): JSX.Element {
  const all = ongoing();
  const brief = all.find(isBrief);
  const items = useLasting(brief && beatOf(brief)) ? all : all.filter((item) => !isBrief(item));
  const news = useNews(items);
  const item = news ?? items[0];
  const [isNear, setNear] = useState(false);
  const [isOpen, setOpen] = useState(false);
  const tells = item !== undefined && (news !== undefined || isNear);
  // What it said last goes back into the face with it.
  const said = useRef<Ongoing>();
  if (tells) said.current = item;
  const others = items.length - 1;

  const button = useRef<HTMLButtonElement>(null);
  const words = useRef<HTMLSpanElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = words.current;
    if (!element) return undefined;
    const observer = new ResizeObserver(() => setWidth(element.offsetWidth));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const tone = item?.tone ?? 'mute';
  const about = item ? `${item.title}: ${item.line}` : 'Nothing is going on';
  return (
    <>
      <button
        ref={button}
        type="button"
        class="cp-status-pill cp-nodrag"
        data-tone={tone}
        data-state={item?.state}
        data-tells={tells}
        data-open={isOpen}
        style={{
          '--seen': `${FACE_WIDTH + (tells ? width : 0)}px`,
          '--level': Math.max(0.08, Math.min(1, item?.progress ?? 0)),
        }}
        aria-haspopup="dialog"
        aria-expanded={isOpen}
        aria-label={about}
        title={isOpen ? undefined : about}
        onPointerEnter={() => setNear(true)}
        onPointerLeave={() => setNear(false)}
        onFocus={() => setNear(button.current?.matches(':focus-visible') === true)}
        onBlur={() => setNear(false)}
        onClick={() => setOpen(!isOpen)}
      >
        <span class="cp-status-clip">
          <span class="cp-status-island">
            <span class="cp-status-water" data-on={item?.progress !== undefined}>
              <svg class="cp-status-wave" viewBox="0 0 8 84" aria-hidden="true">
                <path d={WAVE} />
              </svg>
            </span>
            {/* A new expression is a new face, so it springs up instead of switching. */}
            <span class="cp-status-face" key={`${tone} ${item?.state}`}>
              <Face tone={tone} look={item && LOOKS[item.state]} size={26} />
            </span>
            <span class="cp-status-body" ref={words}>
              <span class="cp-status-words" key={said.current && beatOf(said.current)}>
                <span class="cp-status-label">{said.current?.label}</span>
                {said.current?.loader && <LoaderLogo loader={said.current.loader} size={14} />}
                {others > 0 && <Chip>+{others}</Chip>}
              </span>
            </span>
          </span>
        </span>
      </button>
      {isOpen && (
        <Popover
          anchor={button}
          align="end"
          class="cp-pop cp-status-list"
          role="dialog"
          aria-label="What Axial is doing"
          onDismiss={() => setOpen(false)}
        >
          {items.length > 0 ? (
            <div class="cp-rows">
              {items.map((one) => (
                <Row key={one.key} item={one} onOpen={() => setOpen(false)} />
              ))}
            </div>
          ) : (
            <p>Nothing is going on. Downloads, games and what Axial does in the background show up here.</p>
          )}
          {route.value.name !== 'downloads' && (
            <Button
              variant="secondary"
              icon="download"
              full
              onClick={() => {
                setOpen(false);
                navigate({ name: 'downloads' });
              }}
            >
              Open downloads
            </Button>
          )}
        </Popover>
      )}
    </>
  );
}
