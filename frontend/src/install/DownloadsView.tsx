import type { ComponentChildren, JSX } from 'preact';
import { Button, Empty, Meter } from '../ui/Atoms';
import { formatFailureTime, RetryInstall } from './DownloadFailureNotice';
import { Face } from '../ui/Face';
import { Icon } from '../ui/Icons';
import { InstanceTile } from '../ui/InstanceVisual';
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
    mark = <LoaderLogo loader={loaderKeyFromComponentId(item.loader?.component_id)} size={18} class="cp-dl-logo" />;
  } else if (content.kind === 'uninstall') {
    mark = <Icon name="trash" size={16} />;
  } else {
    const kinds = content.kind === 'modpack' ? ['modpack' as const] : content.selections.map((pick) => pick.kind);
    mark = (
      <Icon name={kinds.every((kind) => kind === kinds[0]) && kinds[0] ? KIND_ICON[kinds[0]] : 'download'} size={16} />
    );
  }
  return (
    <span class="cp-dl-lead" aria-hidden="true">
      {mark}
    </span>
  );
}

/** The instance it goes into, unless that is what the entry is called. */
function Target({ item, title }: { item: InstallItem; title: string }): JSX.Element | null {
  const instanceId = item.content?.instance_id;
  if (!instanceId) return null;
  const instance = instances.value.find((entry) => entry.id === instanceId);
  if (instance?.name === title) return null;
  return (
    <span class="cp-chip cp-dl-into">
      {instance && <InstanceTile inst={instance} />}
      {instance?.name ?? 'A removed instance'}
    </span>
  );
}

function Row({
  item,
  title,
  lead = <Lead item={item} />,
  children,
  end,
}: {
  item: InstallItem;
  title: string;
  /** What stands for it: what is installed, or how it ended. */
  lead?: JSX.Element;
  children?: ComponentChildren;
  end: ComponentChildren;
}): JSX.Element {
  return (
    <div class="cp-row cp-dl-row">
      {lead}
      <div class="cp-dl-id">
        <div class="cp-dl-top">
          <strong>{title}</strong>
          <Target item={item} title={title} />
        </div>
        {children}
      </div>
      <div class="cp-dl-end">{end}</div>
    </div>
  );
}

function FailureRow({ failure }: { failure: DownloadFailure }): JSX.Element {
  const view = failure.viewModel;
  const reasons = [view.summary || 'Install failed.', view.detail, ...view.details.slice(1)].filter(Boolean);
  const dismiss = view.dismiss_action;
  return (
    <Row
      item={failure.item}
      lead={
        <span class="cp-dl-lead" data-face>
          <Face tone={view.tone} size={32} />
        </span>
      }
      title={failure.displayName || view.title || 'Install failed'}
      end={
        <>
          <span class="cp-dl-time">{formatFailureTime(failure.failedAt)}</span>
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
        </>
      }
    >
      <p class="cp-dl-why">{reasons.join(' ')}</p>
    </Row>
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
      <div class="cp-view-page cp-downloads cp-downloads--empty">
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
      </div>
    );
  }

  return (
    <div class="cp-view-page cp-downloads">
      {active && (
        <section class="cp-dl-now" aria-label="Installing now" aria-live="polite">
          <div class="cp-dl-now-row">
            <Lead item={active.item} />
            <div class="cp-dl-id">
              <div class="cp-dl-top">
                <strong>{title}</strong>
                <Target item={active.item} title={title} />
              </div>
              <div class="cp-dl-step">
                <strong>{pct}%</strong>
                <span>{active.activeStep?.label ?? active.label}</span>
                {active.startedAt !== null && (
                  <span class="cp-dl-elapsed">{formatElapsedTime(active.startedAt, now)}</span>
                )}
              </div>
            </div>
          </div>
          <Meter value={pct} height={6} ariaLabel={`Estimated install progress for ${title}`} />
        </section>
      )}

      {failures.length > 0 && (
        <section class="cp-dl-group">
          <h2>Needs attention</h2>
          {failures.map((failure) => (
            <FailureRow key={failure.operationId} failure={failure} />
          ))}
        </section>
      )}

      {queue.length > 0 && (
        <section class="cp-dl-group">
          <h2>{queueView.section_title}</h2>
          {queue.map((item) => (
            <Row
              key={item.queue_id}
              item={item.install_item}
              title={item.label}
              end={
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
              }
            />
          ))}
        </section>
      )}
    </div>
  );
}
