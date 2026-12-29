import type { JSX } from 'preact';
import type { CreateDraftItem } from '../app/route';
import { KIND_ICON } from '../discover/shared';
import { Art } from '../ui/Art';
import { Chip, Fact } from '../ui/Atoms';

/** How many of the picks a version leaves out, and which. */
export function LeftOut({ picks }: { picks: ReadonlyArray<{ title: string }> }): JSX.Element | null {
  return picks.length === 0 ? null : (
    <Chip tone="warn" icon="alert" title={picks.map((pick) => pick.title).join(', ')}>
      {picks.length} will not fit
    </Chip>
  );
}

/** What was picked in Discover and goes into the new instance. */
export function StagedPicks({
  draft,
  dropped,
}: {
  draft: CreateDraftItem[];
  dropped: ReadonlySet<string>;
}): JSX.Element {
  const fits = (item: CreateDraftItem): boolean => !dropped.has(item.canonical_id);
  return (
    <span class="cp-facts">
      {draft.filter(fits).map((item) => (
        <Fact key={item.canonical_id} title={item.version_label && `${item.title} ${item.version_label}`}>
          <Art url={item.icon_url} icon={KIND_ICON[item.kind]} size={16} />
          {item.title}
        </Fact>
      ))}
      <LeftOut picks={draft.filter((item) => !fits(item))} />
    </span>
  );
}
