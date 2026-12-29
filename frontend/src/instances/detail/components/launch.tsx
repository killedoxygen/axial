import type { JSX } from 'preact';
import { Button, Meter, Notice } from '../../../ui/Atoms';
import { Section } from '../../../ui/Page';
import { DownloadFailureNotice } from '../../../install/DownloadFailureNotice';
import { settleWidth } from '../../../ui/motion';
import { clearLaunchNotice } from '../../../launch/state';
import type { LaunchAction } from '../../../launch/action';
import type { LaunchState } from '../../../launch/state';
import type { DownloadFailure } from '../../../install/queue';
import type { InstanceInstallProgress } from '../../../install/status';
import type { SessionNotice } from '../../../generated/SessionNotice';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { InstallQueuedItemViewModel } from '../../../generated/InstallQueuedItemViewModel';
import { launchActionPresentation } from '../../../launch/presenters';

export function LaunchOutcomeNotice({ inst, notice }: { inst: EnrichedInstance; notice: SessionNotice }): JSX.Element {
  return (
    <Notice
      tone={notice.tone}
      alarm={notice.tone === 'err'}
      title={notice.message}
      onDismiss={() => clearLaunchNotice(inst.id)}
    />
  );
}

export function LaunchButton({
  quiet,
  launchAction,
  installQueued,
  installing,
  onLaunch,
  onInstall,
  preparing,
}: {
  quiet: boolean;
  launchAction: LaunchAction;
  installQueued: boolean;
  installing: boolean;
  onLaunch: () => void;
  onInstall: () => void;
  preparing: Extract<LaunchState, { status: 'preparing' }> | null;
}): JSX.Element {
  const { usesInstallAction, label, icon, disabled } = launchActionPresentation({
    launchAction,
    installQueued,
    installing,
    preparing,
  });
  return (
    <Button
      size="lg"
      variant={quiet ? 'secondary' : 'primary'}
      icon={icon}
      busy={Boolean(preparing)}
      disabled={disabled}
      sound={usesInstallAction ? 'bright' : 'launchPress'}
      buttonRef={(button) => settleWidth(button)}
      onClick={usesInstallAction ? onInstall : onLaunch}
    >
      {label}
    </Button>
  );
}

export function InstallBarrierPane({
  installTarget,
  installLabel,
  installQueued,
  installQueuedView,
  installProgress,
  installFailure,
}: {
  installTarget: string;
  installLabel: string;
  installQueued: boolean;
  installQueuedView?: InstallQueuedItemViewModel;
  installProgress: InstanceInstallProgress | null;
  installFailure: DownloadFailure | null;
}): JSX.Element {
  if (installFailure) {
    return (
      <div class="cp-install">
        <DownloadFailureNotice failure={installFailure} />
      </div>
    );
  }

  const pct = installProgress ? Math.max(0, Math.min(100, Math.round(installProgress.pct))) : 0;
  const targetLabel = installLabel || installTarget;
  const heading = installQueued
    ? installQueuedView?.title || installLabel
    : installProgress?.label || 'Installing required files';
  const body = installProgress
    ? ''
    : installQueued
      ? installQueuedView?.summary || `${targetLabel} is waiting in the download queue.`
      : `Axial is preparing the required version files for ${targetLabel}.`;
  const detail = installQueued && !installProgress ? installQueuedView?.detail || '' : '';

  return (
    <Section class="cp-install" title={heading} aria-live="polite">
      {body && <p>{body}</p>}
      <Meter value={pct} height={6} ariaLabel={`Install progress for ${targetLabel}`} />
      {detail && <p>{detail}</p>}
    </Section>
  );
}
