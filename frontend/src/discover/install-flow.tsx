import type { JSX } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Button, Notice } from '../ui/Atoms';
import { Dialog } from '../ui/Modal';
import { formatBytes, plural } from '../ui/format';
import type { ResolutionSelection } from '../generated/ResolutionSelection';
import type { ResolutionPlan } from '../generated/ResolutionPlan';
import { addToInstance, commitInstall, type AddOutcome } from './actions';
import { createInstallWorkflow } from './install-workflow';
import { tagLabel } from './shared';

export interface InstallFlow {
  busy: boolean;
  plan: ResolutionPlan | null;
  installable: ResolutionSelection[];
  staged: ResolutionSelection[];
  /** `loader` is the one that the player was told comes along. */
  add: (selections: ResolutionSelection[], label: string, loader?: string) => Promise<AddOutcome>;
  confirm: () => Promise<AddOutcome>;
  installRest: () => Promise<AddOutcome>;
  cancel: () => void;
}

/** The one way content gets added to an instance from the UI: plan first, and
 * when the plan has conflicts, or a loader that nobody was told about, hold it
 * (render it with InstallConflictSheet) until the person decides. Every add button shares this so none of them can
 * silently drop a conflict outcome. */
export function useInstallFlow(instanceId: string | undefined): InstallFlow {
  const [, redraw] = useState(0);
  const workflow = useRef<ReturnType<typeof createInstallWorkflow> | null>(null);
  workflow.current ??= createInstallWorkflow({ addToInstance, commitInstall }, () => redraw((value) => value + 1));
  const active = workflow.current;
  active.setTarget(instanceId);
  useEffect(() => () => active.dispose(), [active]);

  return {
    ...active.snapshot(),
    add: active.add,
    confirm: active.confirm,
    installRest: active.installRest,
    cancel: active.cancel,
  };
}

export function InstallConflictSheet({
  flow,
  onQueued,
}: {
  flow: InstallFlow;
  /** Called with the selections the decision settled, once the queue has taken them. */
  onQueued?: (settled: ResolutionSelection[], plan?: ResolutionPlan) => void;
}): JSX.Element | null {
  if (!flow.plan) return null;
  const settled = flow.staged;
  const queued = (outcome: AddOutcome): void => {
    if (outcome.status === 'queued') onQueued?.(settled, outcome.plan);
  };
  return (
    <ConflictSheet
      plan={flow.plan}
      busy={flow.busy}
      skipped={flow.installable.length > 0 ? flow.staged.length - flow.installable.length : 0}
      staged={flow.staged.length}
      onCancel={flow.cancel}
      onConfirm={() => void flow.confirm().then(queued)}
      onInstallRest={() => void flow.installRest().then(queued)}
    />
  );
}

function ConflictSheet({
  plan,
  busy,
  skipped,
  staged,
  onCancel,
  onConfirm,
  onInstallRest,
}: {
  plan: ResolutionPlan;
  busy: boolean;
  skipped: number;
  staged: number;
  onCancel: () => void;
  onConfirm: () => void;
  onInstallRest: () => void;
}): JSX.Element {
  const loader = plan.new_game && tagLabel(plan.new_game.loader_key);
  if (loader && plan.conflicts.length === 0) {
    return (
      <Dialog
        title={`This needs ${loader}`}
        lead="The instance has no mod loader yet. Its worlds and settings stay as they are."
        cancel="Cancel"
        busy={busy}
        onClose={onCancel}
        actions={
          <Button busy={busy} onClick={onConfirm} disabled={busy}>
            Install with {loader}
          </Button>
        }
      />
    );
  }
  const toInstall = plan.items.filter((item) => !item.already_installed || item.update);
  const overridable =
    toInstall.length > 0 &&
    plan.conflicts.every((conflict) => conflict.kind === 'incompatible' || conflict.kind === 'existing_file');
  const replacing = plan.conflicts.filter((conflict) => conflict.kind === 'existing_file').length;
  const onlyReplacing = replacing > 0 && replacing === plan.conflicts.length;
  const partial = skipped > 0;
  const files = `${plural(toInstall.length, 'file', 'files')} would be installed${loader ? ` with ${loader}` : ''}${
    plan.total_download_bytes > 0 ? ` (${formatBytes(plan.total_download_bytes)})` : ''
  }.`;
  return (
    <Dialog
      wide
      title={
        overridable
          ? 'This needs a decision'
          : partial
            ? 'Some of this cannot be added here'
            : 'This cannot be added here'
      }
      lead={
        overridable
          ? onlyReplacing
            ? `Replacing overwrites ${plural(replacing, 'file', 'files')} in this instance.`
            : `Installing anyway may crash the game${
                replacing > 0 ? ` and replaces ${plural(replacing, 'existing file', 'existing files')}` : ''
              }. ${files}`
          : partial
            ? `${skipped} of ${staged} will be skipped. The rest can still be installed.`
            : 'Nothing can be installed until this is resolved.'
      }
      cancel={overridable || partial ? 'Cancel' : 'Close'}
      busy={busy}
      onClose={onCancel}
      actions={
        <>
          {partial && (
            <Button onClick={onInstallRest} disabled={busy}>
              Install the rest
            </Button>
          )}
          {overridable && (
            <Button variant={onlyReplacing ? 'danger' : 'primary'} busy={busy} onClick={onConfirm} disabled={busy}>
              {onlyReplacing ? (replacing === 1 ? 'Replace file' : 'Replace files') : 'Install anyway'}
            </Button>
          )}
        </>
      }
    >
      <div class="cp-notices">
        {plan.conflicts.map((conflict, index) => (
          <Notice key={index} tone="warn" title={conflict.title}>
            <p>{conflict.detail}</p>
          </Notice>
        ))}
      </div>
    </Dialog>
  );
}
