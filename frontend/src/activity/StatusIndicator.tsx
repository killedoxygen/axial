import type { JSX } from 'preact';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { navigate, route } from '../app/route';
import { PlayClock } from '../launch/PlayClock';
import { Button, Chip } from '../ui/Atoms';
import { Face } from '../ui/Face';
import { InstanceTile } from '../ui/InstanceVisual';
import { Popover } from '../ui/Popover';
import { RowId } from '../ui/Rows';
import { ongoing, type Ongoing } from './ongoing';

/** Preparations that end at once never show, and those that take longer say what they are and then step back. */
const SHOWS_AFTER_MS = 700;
const TELLS_FOR_MS = 4000;
const LABEL_HOLD_MS = 600;
/** The front of the water, one wave longer than it can be seen at both ends. */
const WAVE = `M0 0H4.5${'c3 5 3 9 0 14s-3 9 0 14'.repeat(3)}H0Z`;

/** The same words for a moment at least, so steps that pass quickly can be read. */
function useSettledLabel(label: string): string {
  const [shown, setShown] = useState(label);
  const shownAt = useRef(performance.now());
  useEffect(() => {
    if (label === shown) return undefined;
    const wait = Math.max(0, LABEL_HOLD_MS - (performance.now() - shownAt.current));
    const timer = window.setTimeout(() => {
      shownAt.current = performance.now();
      setShown(label);
    }, wait);
    return () => window.clearTimeout(timer);
  }, [label, shown]);
  return shown;
}

/** How long something quiet has been going on: too short to show, worth a word, or known. */
function useQuietStage(key: string | undefined): 'new' | 'told' | 'known' {
  const [stage, setStage] = useState<{ key?: string; at: 'told' | 'known' }>({ at: 'known' });
  useEffect(() => {
    if (!key) return undefined;
    const tell = window.setTimeout(() => setStage({ key, at: 'told' }), SHOWS_AFTER_MS);
    const rest = window.setTimeout(() => setStage({ key, at: 'known' }), SHOWS_AFTER_MS + TELLS_FOR_MS);
    return () => {
      window.clearTimeout(tell);
      window.clearTimeout(rest);
    };
  }, [key]);
  return stage.key === key ? stage.at : 'new';
}

function Row({ item, onOpen }: { item: Ongoing; onOpen: () => void }): JSX.Element {
  return (
    <button
      type="button"
      class="cp-row"
      data-tone={item.tone}
      onClick={() => {
        onOpen();
        item.open();
      }}
    >
      <span class="cp-lead">
        {item.inst ? <InstanceTile inst={item.inst} /> : <Face tone={item.tone} look={item.look} />}
      </span>
      <RowId
        title={item.title}
        byline={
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
 * The axolotl that lives in the top bar. It sleeps while Axial does nothing, and wakes, looks around or panics with
 * what goes on. Water rises through it as something gets done. Pressing it lists everything at once.
 */
export function StatusIndicator(): JSX.Element {
  const all = ongoing(route.value);
  const quiet = all.find((item) => item.isQuiet);
  const stage = useQuietStage(quiet?.key);
  const items = stage === 'new' ? all.filter((item) => item !== quiet) : all;
  const elsewhere = items.filter((one) => !one.isHere);
  // What the open page tells is not told again: the axolotl is only awake.
  const item = elsewhere[0];
  const tells = item !== undefined && !(item.isQuiet && stage === 'known');
  const label = useSettledLabel(item?.label ?? '');
  const others = elsewhere.length - 1;

  const [isOpen, setOpen] = useState(false);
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

  const tone = item?.tone ?? (items.length > 0 ? 'accent' : 'mute');
  const told = item ?? items[0];
  const said = told ? `${told.title}: ${told.line}` : 'Nothing is going on';
  return (
    <>
      <button
        ref={button}
        type="button"
        class="cp-status-pill cp-nodrag"
        data-tone={tone}
        data-mood={item?.mood}
        data-tells={tells}
        data-open={isOpen}
        aria-haspopup="dialog"
        aria-expanded={isOpen}
        aria-label={said}
        title={isOpen ? undefined : said}
        onClick={() => setOpen(!isOpen)}
      >
        <span
          class="cp-status-water"
          data-on={item?.progress !== undefined}
          style={{ '--level': item?.progress === undefined ? 0 : Math.max(0.08, Math.min(1, item.progress)) }}
        >
          <svg class="cp-status-wave" viewBox="0 0 8 84" aria-hidden="true">
            <path d={WAVE} />
          </svg>
        </span>
        {/* A new expression is a new face, so it pops up instead of switching. */}
        <span class="cp-status-face" key={`${tone} ${item?.look} ${item?.mood}`}>
          <Face tone={tone} look={item?.look} size={26} />
        </span>
        <span class="cp-status-body" style={{ width: tells ? width : 0 }}>
          <span class="cp-status-words" ref={words}>
            <span class="cp-status-label">{label || item?.label}</span>
            {others > 0 && <Chip>+{others}</Chip>}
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
              size="sm"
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
