import type { JSX } from 'preact';
import { Art } from '../ui/Art';
import { Button, Chip, Empty, Fact, Meter } from '../ui/Atoms';
import { formatFailureTime, RetryInstall } from './DownloadFailureNotice';
import { Face } from '../ui/Face';
import { Icon } from '../ui/Icons';
import { InstanceTile } from '../ui/InstanceVisual';
import { Item } from '../ui/Item';
import { Page, Section } from '../ui/Page';
import { instances } from '../instances/state';
import { navigate, openCreate } from '../app/route';
import { useNowTicker } from '../ui/use-now';
import { KIND_ICON } from '../discover/shared';
import { loaderKeyFromComponentId } from '../create/defaults';
import { LoaderLogo } from '../create/loader-logos';
import type { InstallItem } from '../generated/InstallItem';
import type { InstallQueuedItemViewModel } from '../generated/InstallQueuedItemViewModel';
import {
  activeDownload,
  downloadFailures,
  downloadQueue,
  installProgress,
  removeQueuedInstall,
  dismissInstallFailure,
  type ActiveDownload,
  type DownloadFailure,
} from './queue';

function formatElapsedTime(startedAt: number, now: number): string {
  const elapsedSeconds = Math.max(0, Math.floor((now - startedAt) / 1000));
  if (elapsedSeconds < 60) return `${elapsedSeconds}s elapsed`;
  const minutes = Math.floor(elapsedSeconds / 60);
  const seconds = elapsedSeconds % 60;
  if (minutes < 60) return `${minutes}m ${seconds.toString().padStart(2, '0')}s elapsed`;
  const hours = Math.floor(minutes / 60);
  const remainingMinutes = minutes % 60;
  return `${hours}h ${remainingMinutes.toString().padStart(2, '0')}m elapsed`;
}

/** What is being installed: the loader's mark for a game install, the content kind for content. */
function Lead({ item }: { item: InstallItem }): JSX.Element {
  const content = item.content?.action;
  let mark: JSX.Element;
  if (!content) {
    mark = <LoaderLogo loader={loaderKeyFromComponentId(item.loader?.component_id)} />;
  } else if (content.kind === 'uninstall') {
    mark = <Icon name="trash" size={16} />;
  } else {
    const kinds = content.kind === 'modpack' ? ['modpack' as const] : content.selections.map((pick) => pick.kind);
    mark = (
      <Icon name={kinds.every((kind) => kind === kinds[0]) && kinds[0] ? KIND_ICON[kinds[0]] : 'download'} size={16} />
    );
  }
  return <Art>{mark}</Art>;
}

/** The instance it goes into, unless that is what the entry is called. */
function Target({ item, title }: { item: InstallItem; title: string }): JSX.Element | null {
  const instanceId = item.content?.instance_id;
  if (!instanceId) return null;
  const instance = instances.value.find((entry) => entry.id === instanceId);
  if (instance?.name === title) return null;
  return (
    <Chip>
      {instance && <InstanceTile inst={instance} />}
      {instance?.name ?? 'A removed instance'}
    </Chip>
  );
}

function FailureRow({ failure }: { failure: DownloadFailure }): JSX.Element {
  const view = failure.viewModel;
  const reasons = [view.summary || 'Install failed.', view.detail].filter(Boolean);
  const title = failure.displayName || view.title || 'Install failed';
  return (
    <div class="cp-row">
      <Item art={<Face tone={view.tone} size={36} />} title={title} line={reasons.join(' ')} wrap>
        <Target item={failure.item} title={title} />
      </Item>
      <Fact>{formatFailureTime(failure.failedAt)}</Fact>
      <span class="cp-acts">
        {view.tone === 'err' && <RetryInstall failure={failure} />}
        <Button variant="ghost" onClick={() => void dismissInstallFailure(failure)}>
          Dismiss
        </Button>
      </span>
    </div>
  );
}

function UnsettledRow({ item }: { item: InstallQueuedItemViewModel }): JSX.Element {
  return (
    <div class="cp-row">
      <Item
        art={<Face tone="warn" size={36} />}
        title={item.label}
        line="Files of this instance can't be changed right now. Axial tries again by itself."
        wrap
      >
        <Target item={item.install_item} title={item.label} />
      </Item>
    </div>
  );
}

function Now({ active }: { active: ActiveDownload }): JSX.Element {
  const now = useNowTicker(true);
  const { pct, label } = installProgress.value ?? { pct: 0, label: '' };
  const title = active.displayName || active.item.version_id;
  return (
    <section class="cp-dl-now" aria-label="Installing now" aria-live="polite">
      <Item
        art={<Lead item={active.item} />}
        title={title}
        line={
          <span class="cp-dl-step">
            <b>{pct}%</b>
            <span>{label}</span>
            {active.startedAt !== null && <span>{formatElapsedTime(active.startedAt, now)}</span>}
          </span>
        }
      >
        <Target item={active.item} title={title} />
      </Item>
      <Meter value={pct} height={6} ariaLabel={`Estimated install progress for ${title}`} />
    </section>
  );
}

export function DownloadsView(): JSX.Element {
  const active = activeDownload.value;
  const unsettled = downloadQueue.value.filter((item) => item.is_unsettled);
  const queue = downloadQueue.value.filter((item) => !item.is_unsettled);
  const failures = downloadFailures.value;

  if (!active && failures.length === 0 && downloadQueue.value.length === 0) {
    return (
      <Page>
        <Empty
          title="No queued installs"
          actions={
            <>
              <Button variant="secondary" icon="compass" onClick={() => navigate({ name: 'discover' })}>
                Browse Discover
              </Button>
              <Button variant="secondary" icon="plus" onClick={openCreate}>
                New instance
              </Button>
            </>
          }
        />
      </Page>
    );
  }

  return (
    <Page>
      {active && <Now active={active} />}

      {unsettled.length + failures.length > 0 && (
        <Section title="Needs attention">
          <div class="cp-rows">
            {unsettled.map((item) => (
              <UnsettledRow key={item.queue_id} item={item} />
            ))}
            {failures.map((failure) => (
              <FailureRow key={failure.operationId} failure={failure} />
            ))}
          </div>
        </Section>
      )}

      {queue.length > 0 && (
        <Section title="Up next">
          <div class="cp-rows">
            {queue.map((item) => (
              <div key={item.queue_id} class="cp-row">
                <Item art={<Lead item={item.install_item} />} title={item.label}>
                  <Target item={item.install_item} title={item.label} />
                </Item>
                <Button
                  variant="ghost"
                  label="Remove from queue"
                  onClick={() => void removeQueuedInstall(item.queue_id)}
                >
                  Remove
                </Button>
              </div>
            ))}
          </div>
        </Section>
      )}
    </Page>
  );
}
