import type { JSX } from 'preact';
import { Art } from '../ui/Art';
import { Button, Empty, Fact, Meter } from '../ui/Atoms';
import { formatFailureTime, RetryInstall } from './DownloadFailureNotice';
import { Face } from '../ui/Face';
import { Icon } from '../ui/Icons';
import { InstanceTile } from '../ui/InstanceVisual';
import { Item } from '../ui/Item';
import { Page, PageTop, Section } from '../ui/Page';
import { instances } from '../instances/state';
import { navigate, openCreate } from '../app/route';
import { useNowTicker } from '../ui/use-now';
import { KIND_ICON } from '../discover/shared';
import { loaderKeyFromComponentId } from '../create/defaults';
import { LoaderLogo } from '../create/loader-logos';
import type { InstallItem } from '../generated/InstallItem';
import {
  activeDownload,
  downloadFailures,
  downloadQueue,
  removeQueuedInstall,
  dismissInstallFailure,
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
    <Fact>
      {instance && <InstanceTile inst={instance} />}
      {instance?.name ?? 'A removed instance'}
    </Fact>
  );
}

function FailureRow({ failure }: { failure: DownloadFailure }): JSX.Element {
  const view = failure.viewModel;
  const reasons = [view.summary || 'Install failed.', view.detail, ...view.details.slice(1)].filter(Boolean);
  const dismiss = view.dismiss_action;
  const title = failure.displayName || view.title || 'Install failed';
  return (
    <div class="cp-row">
      <Item art={<Face tone={view.tone} size={36} />} title={title} line={reasons.join(' ')} wrap>
        <Target item={failure.item} title={title} />
      </Item>
      <Fact>{formatFailureTime(failure.failedAt)}</Fact>
      <span class="cp-acts">
        {view.tone === 'err' && <RetryInstall failure={failure} size="sm" />}
        <Button
          variant="ghost"
          size="sm"
          onClick={() => void dismissInstallFailure(failure)}
          disabled={dismiss?.enabled !== true}
          title={dismiss?.disabled_reason || undefined}
        >
          {dismiss?.label || 'Dismiss'}
        </Button>
      </span>
    </div>
  );
}

export function DownloadsView(): JSX.Element {
  const active = activeDownload.value;
  const { items: queue, view_model: queueView } = downloadQueue.value;
  const failures = downloadFailures.value;
  const now = useNowTicker(Boolean(active));

  const title = active ? active.displayName || active.item.version_id : '';
  const pct = active?.pct ?? 0;

  if (!active && failures.length === 0 && queue.length === 0) {
    return (
      <Page>
        <PageTop title="Downloads" />
        <Empty
          title={queueView.empty_title}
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
      <PageTop title="Downloads" />
      {active && (
        <section class="cp-dl-now" aria-label="Installing now" aria-live="polite">
          <Item
            art={<Lead item={active.item} />}
            title={title}
            line={
              <span class="cp-dl-step">
                <b>{pct}%</b>
                <span>{active.activeStep?.label ?? active.label}</span>
                {active.startedAt !== null && <span>{formatElapsedTime(active.startedAt, now)}</span>}
              </span>
            }
          >
            <Target item={active.item} title={title} />
          </Item>
          <Meter value={pct} height={6} ariaLabel={`Estimated install progress for ${title}`} />
        </section>
      )}

      {failures.length > 0 && (
        <Section title="Needs attention">
          <div class="cp-rows">
            {failures.map((failure) => (
              <FailureRow key={failure.operationId} failure={failure} />
            ))}
          </div>
        </Section>
      )}

      {queue.length > 0 && (
        <Section title={queueView.section_title}>
          <div class="cp-rows">
            {queue.map((item) => (
              <div key={item.queue_id} class="cp-row">
                <Item art={<Lead item={item.install_item} />} title={item.label}>
                  <Target item={item.install_item} title={item.label} />
                </Item>
                <button
                  type="button"
                  class="cp-btn cp-btn--sm cp-btn--ghost"
                  aria-label={item.remove_action.label}
                  title={item.remove_action.disabled_reason || undefined}
                  disabled={!item.remove_action.enabled}
                  onClick={() => void removeQueuedInstall(item.queue_id)}
                >
                  <span>Remove</span>
                </button>
              </div>
            ))}
          </div>
        </Section>
      )}
    </Page>
  );
}
