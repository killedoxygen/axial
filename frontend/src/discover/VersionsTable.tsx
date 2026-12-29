import type { JSX } from 'preact';
import { useMemo, useState } from 'preact/hooks';
import { Button, Chip, Count, Empty, Fact } from '../ui/Atoms';
import { Item } from '../ui/Item';
import { Section } from '../ui/Page';
import { SelectField, type SelectFieldOption } from '../ui/Select';
import { formatBytes, formatCount, formatDate, plural } from '../ui/format';
import type { ContentDetail } from '../generated/ContentDetail';
import type { ContentVersion } from '../generated/ContentVersion';
import type { ReleaseChannel } from '../generated/ReleaseChannel';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { ContentAction } from './ContentAction';
import type { InstallFlow } from './install-flow';
import { compareMcDesc, tagLabel, usesLoaderFilter, versionFits } from './shared';

const CHANNELS: SelectFieldOption<'' | ReleaseChannel>[] = [
  { value: '', label: 'All channels' },
  { value: 'release', label: 'Release' },
  { value: 'beta', label: 'Beta' },
  { value: 'alpha', label: 'Alpha' },
];
const FIRST_PAGE = 10;
const GAME_VERSIONS_SHOWN = 3;

/** The distinct values across the versions, under an "any" choice. */
function valueOptions(
  versions: ContentVersion[],
  read: (version: ContentVersion) => string[],
  any: string,
  order: (a: string, b: string) => number,
  label: (value: string) => string = (value) => value,
): SelectFieldOption<string>[] {
  const values = [...new Set(versions.flatMap(read))].sort(order);
  return [{ value: '', label: any }, ...values.map((value) => ({ value, label: label(value) }))];
}

/** Every version of a project. A target instance starts the filters on what fits it; they stay editable. */
export function VersionsTable({
  detail,
  instance,
  flow,
}: {
  detail: ContentDetail;
  instance: EnrichedInstance | null;
  flow: InstallFlow;
}): JSX.Element {
  const versions = detail.versions;
  const [showAll, setShowAll] = useState(false);
  const [channel, setChannel] = useState<'' | ReleaseChannel>('');
  const [minecraft, setMinecraft] = useState(() => {
    const wanted = instance?.version_display.minecraft_label ?? '';
    return versions.some((version) => version.game_versions.includes(wanted)) ? wanted : '';
  });
  const [loader, setLoader] = useState(() => {
    const wanted = instance && usesLoaderFilter(detail.kind) ? instance.version_display.loader_key : '';
    return versions.some((version) => version.loaders.includes(wanted)) ? wanted : '';
  });

  const options = useMemo(
    () => ({
      channel: CHANNELS.filter((option) => !option.value || versions.some((v) => v.channel === option.value)),
      minecraft: valueOptions(versions, (v) => v.game_versions, 'Any version', compareMcDesc),
      loader: valueOptions(
        versions,
        (v) => v.loaders,
        'Any loader',
        (a, b) => a.localeCompare(b),
        tagLabel,
      ),
    }),
    [versions],
  );
  const filtered = versions.filter(
    (version) =>
      (!channel || version.channel === channel) &&
      (!minecraft || version.game_versions.includes(minecraft)) &&
      (!loader || version.loaders.includes(loader)),
  );
  const shown = showAll ? filtered : filtered.slice(0, FIRST_PAGE);
  const older = filtered.length - shown.length;

  return (
    <Section
      class="cp-content-section"
      title="Versions"
      beside={<Count label={plural(filtered.length, 'version', 'versions')}>{filtered.length}</Count>}
      tools={
        <>
          {options.channel.length > 2 && (
            <SelectField value={channel} onChange={setChannel} options={options.channel} ariaLabel="Channel" />
          )}
          {options.loader.length > 2 && (
            <SelectField value={loader} onChange={setLoader} options={options.loader} ariaLabel="Loader" />
          )}
          {options.minecraft.length > 2 && (
            <SelectField
              value={minecraft}
              onChange={setMinecraft}
              options={options.minecraft}
              ariaLabel="Minecraft version"
            />
          )}
        </>
      }
    >
      <div class="cp-table cp-table--sm cp-content-versions" role="table">
        <div class="cp-tr cp-th" role="row">
          <span role="columnheader">Version</span>
          <span role="columnheader">Supports</span>
          <span role="columnheader" data-extra>
            Published
          </span>
          <span role="columnheader" data-extra>
            Downloads
          </span>
          <span role="columnheader" data-extra>
            Size
          </span>
          <span />
        </div>
        {shown.map((version) => {
          const fits = versionFits(version, detail.kind, instance);
          const file = version.files.find((entry) => entry.primary) ?? version.files[0];
          const hidden = version.game_versions.length - GAME_VERSIONS_SHOWN;
          return (
            <div key={version.id} class="cp-tr" role="row" data-off={!fits}>
              <span role="cell">
                <Item title={version.version_number} tip={version.name}>
                  {version.channel !== 'release' && (
                    <Chip tone={version.channel === 'beta' ? 'warn' : 'err'}>{tagLabel(version.channel)}</Chip>
                  )}
                </Item>
              </span>
              <span class="cp-facts" role="cell">
                {version.loaders.map((entry) => (
                  <Chip key={entry}>{tagLabel(entry)}</Chip>
                ))}
                {version.game_versions.slice(0, GAME_VERSIONS_SHOWN).map((entry) => (
                  <Chip key={entry}>{entry}</Chip>
                ))}
                {hidden > 0 && (
                  <Chip title={version.game_versions.slice(GAME_VERSIONS_SHOWN).join(', ')}>+{hidden}</Chip>
                )}
              </span>
              <span role="cell" data-extra>
                <Fact>{formatDate(version.published)}</Fact>
              </span>
              <span role="cell" data-extra>
                <Fact>{formatCount(version.downloads)}</Fact>
              </span>
              <span role="cell" data-extra>
                <Fact>{file?.size ? formatBytes(file.size) : ''}</Fact>
              </span>
              <span class="cp-acts" role="cell">
                <ContentAction
                  item={detail}
                  version={version}
                  instance={instance}
                  flow={flow}
                  creates={detail.kind === 'modpack'}
                  unfit={instance && !fits ? `Does not fit ${instance.version_display.summary_label}` : undefined}
                />
              </span>
            </div>
          );
        })}
      </div>
      {filtered.length === 0 && (
        <Empty
          title="No versions match"
          actions={
            <Button
              variant="secondary"
              onClick={() => {
                setChannel('');
                setMinecraft('');
                setLoader('');
              }}
            >
              Clear filters
            </Button>
          }
        />
      )}
      {older > 0 && (
        <Button variant="secondary" onClick={() => setShowAll(true)}>
          Show {plural(older, 'older version', 'older versions')}
        </Button>
      )}
    </Section>
  );
}
