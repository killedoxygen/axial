import type { ResolutionSelection } from '../generated/ResolutionSelection';
import type { ResolutionPlan } from '../generated/ResolutionPlan';
import type { AddOutcome } from './actions';

type InstallActions = Pick<typeof import('./actions'), 'addToInstance' | 'commitInstall'>;

export interface InstallWorkflowSnapshot {
  /** A decision is on its way. */
  busy: boolean;
  plan: ResolutionPlan | null;
  /** Staged selections a plan without the unavailable ones would keep. */
  installable: ResolutionSelection[];
  /** The selections awaiting the decision. */
  staged: ResolutionSelection[];
}

/** What a game without a mod loader can't show. A shader needs one for the mod that runs it. */
export function needsLoader({ kind }: Pick<ResolutionSelection, 'kind'>): boolean {
  return kind === 'mod' || kind === 'shader_pack';
}

/**
 * Selections that no unavailable conflict blocks, directly or through a
 * dependency. Empty if that leaves none or all, or if a blocked project can't
 * be identified.
 */
export function installableSelections(selections: ResolutionSelection[], plan: ResolutionPlan): ResolutionSelection[] {
  const unavailable = plan.conflicts.filter((conflict) => conflict.kind === 'unavailable');
  if (unavailable.length === 0 || unavailable.some((conflict) => !conflict.canonical_id)) return [];
  const blocked = new Set(unavailable.map((conflict) => conflict.canonical_id!));
  const items = new Map(plan.items.map((item) => [item.canonical_id, item]));
  const isBlocked = (id: string, seen: Set<string>): boolean => {
    if (blocked.has(id)) return true;
    if (seen.has(id)) return false;
    seen.add(id);
    return (items.get(id)?.dependencies ?? []).some(
      (dependency) =>
        dependency.kind === 'required' &&
        dependency.project_id !== undefined &&
        isBlocked(`modrinth:${dependency.project_id}`, seen),
    );
  };
  const kept = selections.filter((selection) => !isBlocked(selection.canonical_id, new Set()));
  return kept.length === selections.length ? [] : kept;
}

/** Holds the decisions that wait for the person. */
export function createInstallWorkflow(actions: InstallActions, onChange: () => void) {
  let instanceId: string | undefined;
  let generation = 0;
  let busy = false;
  /** What is being planned, so that a double click counts once. */
  const planning = new Set<string>();
  /** The oldest first. The next one can be asked for before this one is decided. */
  let pending: { selections: ResolutionSelection[]; label: string; plan: ResolutionPlan }[] = [];

  const reset = (): void => {
    generation += 1;
    busy = false;
    planning.clear();
    pending = [];
  };

  const setTarget = (next: string | undefined): void => {
    if (next === instanceId) return;
    instanceId = next;
    reset();
  };

  const add = async (selections: ResolutionSelection[], label: string, loader?: string): Promise<AddOutcome> => {
    const content = selections.map((selection) => selection.canonical_id).join();
    if (!instanceId || planning.has(content)) return { status: 'failed' };
    const requestGeneration = generation;
    const captured = selections.map((selection) => ({ ...selection }));
    planning.add(content);
    const outcome = await actions.addToInstance(instanceId, captured, label, loader);
    if (requestGeneration !== generation) return { status: 'superseded' };
    planning.delete(content);
    if (outcome.status === 'needs-confirmation' && outcome.plan) {
      pending.push({ selections: captured, label, plan: outcome.plan });
      onChange();
    }
    return outcome;
  };

  const confirm = async (): Promise<AddOutcome> => {
    const staged = pending[0];
    if (!instanceId || !staged || busy) return { status: 'failed' };
    const target = instanceId;
    const requestGeneration = generation;
    busy = true;
    onChange();
    try {
      const { selections, label, plan } = staged;
      const outcome = await actions.commitInstall(target, selections, label, plan, plan.conflicts.length > 0);
      if (requestGeneration !== generation) return { status: 'superseded' };
      pending.shift();
      return outcome;
    } finally {
      if (requestGeneration === generation) {
        busy = false;
        onChange();
      }
    }
  };

  const cancel = (): void => {
    if (busy) return;
    pending.shift();
    onChange();
  };

  /** Plan again without the unavailable selections; the new plan decides. */
  const installRest = async (): Promise<AddOutcome> => {
    const staged = pending[0];
    if (!staged || busy) return { status: 'failed' };
    const rest = installableSelections(staged.selections, staged.plan);
    if (rest.length === 0) return { status: 'failed' };
    pending.shift();
    onChange();
    return add(rest, staged.label, staged.plan.new_game?.loader_key);
  };

  return {
    snapshot: (): InstallWorkflowSnapshot => {
      const staged = pending[0];
      return {
        busy,
        plan: staged?.plan ?? null,
        installable: staged ? installableSelections(staged.selections, staged.plan) : [],
        staged: staged?.selections ?? [],
      };
    },
    setTarget,
    add,
    confirm,
    installRest,
    cancel,
    dispose: reset,
  };
}
