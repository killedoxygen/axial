import type { JSX } from 'preact';
import { Meter, Notice, SplitButton } from '../../../ui/Atoms';
import { DownloadFailureNotice } from '../../../install/DownloadFailureNotice';
import { openContextMenu } from '../../../ui/ContextMenu';
import { clearLaunchNotice } from '../../../launch/state';
import type { LaunchState } from '../../../launch/state';
import type { DownloadFailure } from '../../../install/queue';
import type { InstanceInstallProgress } from '../../../install/status';
import type { InstanceLaunchAction } from '../../../generated/InstanceLaunchAction';
import type { SessionNotice } from '../../../generated/SessionNotice';
import type { EnrichedInstance } from '../../../generated/EnrichedInstance';
import type { InstallQueuedItemViewModel } from '../../../generated/InstallQueuedItemViewModel';
import { launchActionPresentation } from '../../../launch/presenters';
import { openInstanceFolder } from '../instance-actions';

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

export function LaunchSplitButton({
  inst,
  launchAction,
  installQueued,
  installQueuedView,
  installProgress,
  onLaunch,
  onInstall,
  onOpenLogs,
  onOpenSettings,
  preparing,
}: {
  inst: EnrichedInstance;
  launchAction: InstanceLaunchAction;
  installQueued: boolean;
  installQueuedView?: InstallQueuedItemViewModel;
  installProgress: { pct: number; label: string } | null;
  onLaunch: () => void;
  onInstall: () => void;
  onOpenLogs: () => void;
  onOpenSettings: () => void;
  preparing: Extract<LaunchState, { status: 'preparing' }> | null;
}): JSX.Element {
  const { progress, usesInstallAction, label, icon, pct, disabled } = launchActionPresentation({
    launchAction,
    installQueued,
    installQueuedView,
    installProgress,
    preparing,
  });
  const primaryAction = usesInstallAction ? onInstall : onLaunch;
  return (
    <SplitButton
      size="lg"
      label="Instance actions"
      menuLabel="Instance options"
      icon={icon}
      busy={Boolean(progress)}
      progress={progress?.determinate ? pct : null}
      // A launch being prepared reports a measured figure; an install's fill is an estimate, so it has no number.
      trailing={preparing && progress?.determinate && <span class="cp-btn-note">{Math.round(pct)}%</span>}
      disabled={disabled}
      sound={usesInstallAction ? 'bright' : 'launchPress'}
      onClick={primaryAction}
      onMenu={(e) =>
        openContextMenu(e, [
          { icon: 'settings', label: 'Launch settings', onSelect: onOpenSettings },
          { icon: 'terminal', label: 'View launch logs', onSelect: onOpenLogs },
          { label: '', onSelect: () => {}, divider: true },
          { icon: 'folder', label: 'Open instance folder', onSelect: () => void openInstanceFolder(inst.id) },
          {
            icon: 'folder',
            label: 'Open resource packs folder',
            onSelect: () => void openInstanceFolder(inst.id, 'resourcepacks'),
          },
          {
            icon: 'folder',
            label: 'Open shader packs folder',
            onSelect: () => void openInstanceFolder(inst.id, 'shaderpacks'),
          },
        ])
      }
    >
      {label}
    </SplitButton>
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
      <section class="cp-install">
        <DownloadFailureNotice failure={installFailure} />
      </section>
    );
  }

  // The Launch button already names the step and how far it is; this says why the tabs are away, and shows it.
  const pct = installProgress ? Math.max(0, Math.min(100, Math.round(installProgress.pct))) : 0;
  const targetLabel = installLabel || installTarget;
  const heading = installQueued ? installQueuedView?.title || installLabel : 'Installing required files';
  const body = installProgress
    ? ''
    : installQueued
      ? installQueuedView?.summary || `${targetLabel} is waiting in the download queue.`
      : `Axial is preparing the required version files for ${targetLabel}.`;
  const detail = installQueued && !installProgress ? installQueuedView?.detail || '' : '';

  return (
    <section class="cp-install" aria-live="polite">
      <div class="cp-install-copy">
        <h2>{heading}</h2>
        {body && <p>{body}</p>}
      </div>
      <Meter value={pct} height={6} ariaLabel={`Install progress for ${targetLabel}`} />
      {detail && <div class="cp-install-foot">{detail}</div>}
    </section>
  );
}
