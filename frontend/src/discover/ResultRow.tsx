import { useComputed } from '@preact/signals';
import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Chip, Fact } from '../ui/Atoms';
import { Art, Picture } from '../ui/Art';
import { Item, ItemGhost } from '../ui/Item';
import type { ContentKind } from '../generated/ContentKind';
import type { SearchItem } from '../generated/SearchItem';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { ContentAction } from './ContentAction';
import { scheduleDetailPrefetch } from './detail-cache';
import type { InstallFlow } from './install-flow';
import { ContentStats, KIND_ICON, KIND_NOUN, tagLabel } from './shared';
import { resultInHand } from './state';
import { inHandResult } from './use-result-keys';

const PREFETCH_HOVER_MS = 150;
const PREFETCH_FOCUS_MS = 250;

/** The screenshot that the author chose, or else the art. */
function Cover({ item }: { item?: SearchItem }): JSX.Element {
  const [failed, setFailed] = useState<string | null>(null);
  const url = item?.cover_url;
  if (item && (!url || failed === url)) return <Art url={item.icon_url} icon={KIND_ICON[item.kind]} />;
  return (
    <span class="cp-wide" aria-hidden="true">
      {url && <Picture url={url} onFail={() => setFailed(url)} />}
    </span>
  );
}

/** The row opens its details, its action doesn't. */
export function ResultRow({
  item,
  browsing,
  covers,
  instance,
  flow,
  onOpen,
}: {
  item: SearchItem;
  /** The kind being browsed; a project of several kinds is listed under each and says which it mainly is. */
  browsing: ContentKind;
  covers: boolean;
  instance: EnrichedInstance | null;
  flow: InstallFlow;
  onOpen: () => void;
}): JSX.Element {
  // Asked here, so that another row in hand draws only the two rows it is about.
  const inHand = useComputed(() => inHandResult.value === item.canonical_id).value;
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
    <div
      class="cp-tr"
      role="listitem"
      data-press="true"
      data-result={item.canonical_id}
      data-active={inHand}
      onMouseMove={
        inHand
          ? undefined
          : () => {
              resultInHand.value = item.canonical_id;
            }
      }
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
    </div>
  );
}

export function ResultGhost({ covers }: { covers: boolean }): JSX.Element {
  return (
    <div class="cp-tr">
      <ItemGhost art={covers ? <Cover /> : <Art />} />
    </div>
  );
}
