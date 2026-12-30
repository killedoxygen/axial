import { installContent, planContent } from '../content/api';
import { showInstallNotice } from '../install/queue';
import { plural } from '../ui/format';
import { toast, errMessage } from '../app/toast';
import type { ResolutionSelection } from '../generated/ResolutionSelection';
import type { ResolutionPlan } from '../generated/ResolutionPlan';

export interface AddOutcome {
  status: 'queued' | 'needs-confirmation' | 'failed' | 'superseded';
  plan?: ResolutionPlan;
  error?: string;
}

/** `loader` is the one that the player was told comes along. */
export async function addToInstance(
  instanceId: string,
  selections: ResolutionSelection[],
  label: string,
  loader?: string,
): Promise<AddOutcome> {
  let plan: ResolutionPlan;
  try {
    plan = await planContent({ kind: 'instance', instance_id: instanceId }, selections);
  } catch (error) {
    const message = errMessage(error);
    toast(message, 'err');
    return { status: 'failed', error: message };
  }

  if (plan.conflicts.length > 0 || (plan.new_game && plan.new_game.loader_key !== loader)) {
    return { status: 'needs-confirmation', plan };
  }

  return commitInstall(instanceId, selections, label, plan);
}

export async function commitInstall(
  instanceId: string,
  selections: ResolutionSelection[],
  label: string,
  plan?: ResolutionPlan,
  allowIncompatible = false,
): Promise<AddOutcome> {
  // Confirming a reviewed plan replaces exactly the existing files it named.
  const replaceFiles =
    allowIncompatible && plan
      ? plan.conflicts.flatMap((conflict) =>
          conflict.kind === 'existing_file' && conflict.path ? [conflict.path] : [],
        )
      : [];
  try {
    const newGame = plan?.new_game?.version_id;
    showInstallNotice(await installContent(instanceId, selections, allowIncompatible, replaceFiles, label, newGame));
  } catch (error) {
    const message = errMessage(error);
    toast(message, 'err');
    return { status: 'failed', error: message };
  }

  return { status: 'queued', plan };
}

/** For what is queued without a row that shows how far it is. */
export function tellQueued(label: string, plan?: ResolutionPlan): void {
  const extra = plan ? plan.items.filter((item) => item.reason === 'dependency' && !item.already_installed).length : 0;
  const suffix = extra > 0 ? ` with ${plural(extra, 'dependency', 'dependencies')}` : '';
  toast(`Queued ${label}${suffix}`, 'info');
}
