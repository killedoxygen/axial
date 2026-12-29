import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Chip, Fact } from '../ui/Atoms';
import { Art, Picture } from '../ui/Art';
import { Item, ItemGhost } from '../ui/Item';
import { hashStr } from '../app/tokens';
import { accentHue } from '../app/theme';
import { resolveTileHue } from '../ui/look-guardian';
import type { ContentKind } from '../generated/ContentKind';
import type { SearchItem } from '../generated/SearchItem';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { ContentAction } from './ContentAction';
import { scheduleDetailPrefetch } from './detail-cache';
import type { InstallFlow } from './install-flow';
import { ContentStats, KIND_ICON, KIND_NOUN, tagLabel } from './shared';

const PREFETCH_HOVER_MS = 150;
const PREFETCH_FOCUS_MS = 250;

/**
 * Where looks are what is being chosen, a result leads with the screenshot its author chose, its own art in the
 * corner. With no screenshot the art stands alone, on a ground of its own colours or, without art, of its name's.
 */
function Cover({ item }: { item?: SearchItem }): JSX.Element {
  const [failed, setFailed] = useState<string | null>(null);
  const url = item?.cover_url;
  const shown = url !== undefined && failed !== url;
  return (
    <span
      class={item && !shown ? 'cp-wide cp-discover-cover cp-tile-ground' : 'cp-wide cp-discover-cover'}
      style={item && !shown ? { '--cp-tile-h': resolveTileHue(hashStr(item.title) % 360, accentHue.value) } : undefined}
      aria-hidden="true"
    >
      {shown && <Picture url={url} onFail={() => setFailed(url)} />}
      {item && <Art url={item.icon_url} icon={KIND_ICON[item.kind]} size={shown ? 28 : 52} />}
    </span>
  );
}

/**
 * One result, read left to right: what it is (art, name, author) over one line of what it does, its kinds, how used
 * it is, and the one action on the page's right edge. The row opens its details; the action never does.
 */
export function ResultRow({
  item,
  browsing,
  covers,
  instance,
  flow,
  inHand,
  onHold,
  onOpen,
}: {
  item: SearchItem;
  /** The kind being browsed; a project of several kinds is listed under each and says which it mainly is. */
  browsing: ContentKind;
  covers: boolean;
  instance: EnrichedInstance | null;
  flow: InstallFlow;
  inHand: boolean;
  onHold: () => void;
  onOpen: () => void;
}): JSX.Element {
  const cancelPrefetch = useRef<(() => void) | null>(null);
  const prefetch = (delayMs: number): void => {
    cancelPrefetch.current?.();
    cancelPrefetch.current = scheduleDetailPrefetch(item.canonical_id, delayMs);
  };
  const stopPrefetch = (): void => {
    cancelPrefetch.current?.();
    cancelPrefetch.current = null;
  };
  useEffect(() => stopPrefetch, []);
  useEffect(() => {
    if (inHand) prefetch(PREFETCH_HOVER_MS);
    else stopPrefetch();
  }, [inHand]);

  return (
    <article
      class="cp-tr"
      role="listitem"
      data-press="true"
      data-result={item.canonical_id}
      data-active={inHand}
      onMouseMove={inHand ? undefined : onHold}
      onClick={(event) => {
        if (!(event.target as Element).closest('button, a')) onOpen();
      }}
    >
      <Item
        art={covers ? <Cover item={item} /> : <Art url={item.icon_url} icon={KIND_ICON[item.kind]} />}
        title={
          <button type="button" onClick={onOpen} onFocus={() => prefetch(PREFETCH_FOCUS_MS)} onBlur={stopPrefetch}>
            {item.title}
          </button>
        }
        tip={item.title}
        line={item.summary}
      >
        {item.author && <Fact>by {item.author}</Fact>}
        {item.kind !== browsing && (
          <Chip tone="accent" icon={KIND_ICON[item.kind]} title={`Installs as a ${KIND_NOUN[item.kind]}`}>
            {tagLabel(KIND_NOUN[item.kind])}
          </Chip>
        )}
        <span class="cp-discover-kinds">
          {item.categories.slice(0, 3).map((category) => (
            <Chip key={category}>{tagLabel(category)}</Chip>
          ))}
        </span>
      </Item>
      <ContentStats downloads={item.downloads} follows={item.follows} />
      <span class="cp-acts">
        <ContentAction item={item} instance={instance} flow={flow} inHand={inHand} />
      </span>
    </article>
  );
}

/** A row's shape while the first page is on its way. */
export function ResultGhost({ covers }: { covers: boolean }): JSX.Element {
  return (
    <div class="cp-tr">
      <ItemGhost art={covers ? <Cover /> : <Art />} />
    </div>
  );
}
