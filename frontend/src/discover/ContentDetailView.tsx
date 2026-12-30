import type { JSX } from 'preact';
import { useEffect, useState } from 'preact/hooks';
import { Chip, Empty, Fact } from '../ui/Atoms';
import { Art } from '../ui/Art';
import { ItemGhost } from '../ui/Item';
import { OwnName } from '../ui/OwnName';
import { Page, PageTop } from '../ui/Page';
import { Icon } from '../ui/Icons';
import { Segmented } from '../ui/Segmented';
import { formatAge, formatDate } from '../ui/format';
import type { ContentDetail } from '../generated/ContentDetail';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import { navigate, route } from '../app/route';
import { errMessage } from '../app/toast';
import { ContentAction } from './ContentAction';
import { cachedDetail, loadDetail } from './detail-cache';
import { Gallery } from './Gallery';
import { standing } from './in-instance';
import { InstallConflictSheet, useInstallFlow } from './install-flow';
import { InstallTarget } from './InstallTarget';
import { ExternalLink, ProjectBody } from './markdown';
import {
  ContentStats,
  installCandidate,
  InstanceTargetPicker,
  KIND_ICON,
  KIND_NOUN,
  tagLabel,
  versionFits,
} from './shared';
import { contentTargets, targetInstance, tray } from './state';
import { Picks } from './Picks';
import { VersionsTable } from './VersionsTable';

/** What a narrow page shows one of; a wide one shows both side by side. */
type Part = 'about' | 'versions';

interface Loaded {
  canonicalId: string;
  detail: ContentDetail | null;
  error: string | null;
}

/** One project: what it is with its action, how it looks, then what its author says next to its versions. */
export function ContentDetailView(): JSX.Element {
  const current = route.value;
  const canonicalId = current.name === 'content' ? current.id : '';
  const instance = targetInstance.value;
  const flow = useInstallFlow(instance?.id);
  const [loaded, setLoaded] = useState<Loaded>(() => ({
    canonicalId,
    detail: cachedDetail(canonicalId) ?? null,
    error: null,
  }));

  const [part, setPart] = useState<Part>('about');

  useEffect(() => {
    const cached = cachedDetail(canonicalId) ?? null;
    let active = true;
    setLoaded({ canonicalId, detail: cached, error: null });
    loadDetail(canonicalId)
      .then((detail) => {
        if (active) setLoaded({ canonicalId, detail, error: null });
      })
      .catch((err) => {
        if (active && !cached) setLoaded({ canonicalId, detail: null, error: errMessage(err) });
      });
    return () => {
      active = false;
    };
  }, [canonicalId]);

  const { detail, error } = loaded.canonicalId === canonicalId ? loaded : { detail: null, error: null };

  if (!detail) {
    return (
      <Page>
        {error ? (
          <Empty tone="err" title="Could not load this page">
            {error}
          </Empty>
        ) : (
          <PageTop>
            <ItemGhost art={<Art size={72} />} />
          </PageTop>
        )}
        <Picks />
      </Page>
    );
  }

  const versions = detail.versions ?? [];
  const gallery = detail.gallery ?? [];
  const body = detail.body?.trim();
  const unfit =
    instance && versions.length > 0 && !versions.some((version) => versionFits(version, detail.kind, instance))
      ? `No version supports ${instance.version_display.summary_label}`
      : undefined;

  const candidate = instance && !standing(instance, detail) && installCandidate(versions, detail.kind, instance);
  const isPack = detail.kind === 'modpack';
  const fits = (target: EnrichedInstance): boolean =>
    versions.some((version) => versionFits(version, detail.kind, target));

  return (
    <Page>
      <PageTop
        tools={
          <>
            {instance ? (
              <InstallTarget instance={instance} facts />
            ) : (
              !isPack &&
              tray.value.length === 0 &&
              (contentTargets.value.some(fits) ? (
                <InstanceTargetPicker
                  fits={fits}
                  onPick={(id) => navigate({ name: 'content', id: detail.canonical_id, target: id })}
                />
              ) : (
                contentTargets.value.length > 0 && <Fact>Fits none of your instances</Fact>
              ))
            )}
            <ContentAction item={detail} instance={instance} flow={flow} unfit={unfit} creates={isPack} lead />
          </>
        }
      >
        <Art url={detail.icon_url} icon={KIND_ICON[detail.kind]} size={72} />
        <div class="cp-content-copy">
          <div class="cp-content-name">
            <OwnName name={detail.title} />
            {detail.author && <Fact>by {detail.author}</Fact>}
          </div>
          <p>{detail.summary}</p>
          <div class="cp-facts">
            {[KIND_NOUN[detail.kind], ...detail.categories.slice(0, 3)].map((kind) => (
              <Chip key={kind}>{tagLabel(kind)}</Chip>
            ))}
            <ContentStats downloads={detail.downloads} follows={detail.follows} />
            {detail.updated && (
              <Fact icon="clock" title={`Updated ${formatDate(detail.updated)}`}>
                {formatAge(detail.updated)}
              </Fact>
            )}
            {candidate && (
              <Fact icon="check" title={`What goes into ${instance.name}`}>
                {/\d/.test(candidate.version_number) ? '' : 'Version '}
                {candidate.version_number} fits
              </Fact>
            )}
            {detail.slug && (
              <ExternalLink href={`https://modrinth.com/project/${detail.slug}`} class="cp-fact">
                <Icon name="expand" size={12} />
                Modrinth
              </ExternalLink>
            )}
          </div>
        </div>
      </PageTop>

      <div class="cp-content-parts" data-part={part}>
        {gallery.length > 0 && <Gallery project={detail.title} images={gallery} />}
        {body && versions.length > 0 && (
          <Segmented<Part>
            role="tablist"
            ariaLabel="About this project"
            value={part}
            onChange={setPart}
            options={[
              { value: 'about', label: 'About' },
              { value: 'versions', label: 'Versions' },
            ]}
          />
        )}
        {body && <ProjectBody body={body} title={detail.title} />}
        {versions.length > 0 && (
          <VersionsTable key={instance?.id ?? ''} detail={detail} instance={instance} flow={flow} />
        )}
      </div>

      <InstallConflictSheet flow={flow} />
      <Picks />
    </Page>
  );
}
