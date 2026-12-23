import type { JSX } from 'preact';
import { Button, Notice } from '../ui/Atoms';
import { retryFailedInstall, type DownloadFailure } from './queue';

export function formatFailureTime(timestamp: number): string {
  return new Date(timestamp).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}

export function RetryInstall({ failure, size }: { failure: DownloadFailure; size: 'sm' | 'lg' }): JSX.Element {
  const retry = failure.viewModel.retry_action;
  return (
    <Button
      size={size}
      icon="refresh"
      disabled={retry?.enabled !== true}
      title={retry?.disabled_reason || undefined}
      onClick={() => retryFailedInstall(failure)}
    >
      {retry?.label || 'Retry install'}
    </Button>
  );
}

export function DownloadFailureNotice({ failure }: { failure: DownloadFailure }): JSX.Element {
  const view = failure.viewModel;
  const extraDetails = view.details.slice(1);

  return (
    <Notice tone={view.tone} title={view.title || failure.displayName || 'Install failed'}>
      <p>{view.summary || 'Install failed.'}</p>
      {view.detail && <p>{view.detail}</p>}
      {extraDetails.length > 0 && (
        <div class="cp-notice-details">
          <ul>
            {extraDetails.map((detail) => (
              <li key={detail}>{detail}</li>
            ))}
          </ul>
        </div>
      )}
    </Notice>
  );
}
