import type { JSX } from 'preact';
import { Button, Notice } from '../ui/Atoms';
import { retryFailedInstall, type DownloadFailure } from './queue';

export function formatFailureTime(timestamp: number): string {
  return new Date(timestamp).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });
}

export function RetryInstall({ failure }: { failure: DownloadFailure }): JSX.Element {
  const retry = failure.viewModel.retry_action;
  return (
    <Button
      disabled={retry?.enabled !== true}
      title={retry?.disabled_reason || undefined}
      onClick={() => retryFailedInstall(failure)}
    >
      {retry?.label || 'Try again'}
    </Button>
  );
}

export function DownloadFailureNotice({ failure }: { failure: DownloadFailure }): JSX.Element {
  const view = failure.viewModel;
  const more = view.details.slice(1);

  return (
    <Notice
      tone={view.tone}
      title={view.title || failure.displayName || 'Install failed'}
      details={more.length > 0 ? more.map((line) => <p key={line}>{line}</p>) : undefined}
    >
      <p>{view.summary || 'Install failed.'}</p>
      {view.detail && <p>{view.detail}</p>}
    </Notice>
  );
}
