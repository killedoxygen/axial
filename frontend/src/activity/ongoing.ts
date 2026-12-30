import { navigate } from '../app/route';
import type { LoaderKey } from '../create/defaults';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { Fault } from '../generated/Fault';
import type { SessionSnapshot } from '../generated/SessionSnapshot';
import { brought, current, importing } from '../import/state';
import { activeDownload, downloadFailures, downloadQueue } from '../install/queue';
import { instances } from '../instances/state';
import { launchSessionActivityLabel, launchSessionIsPlaying } from '../launch/presenters';
import { launchSessions, launchState } from '../launch/state';
import type { FaceTone, Look } from '../ui/Face';
import { loaderOf } from '../ui/InstanceVisual';
import { activity, isCrash } from './state';

/** What the axolotl does: each has a face and an act of its own. */
export type OngoingState =
  | 'asleep'
  | 'starting'
  | 'playing'
  | 'stopping'
  | 'fetching'
  | 'removing'
  | 'carrying'
  | 'waiting'
  | 'looking'
  | 'ahead'
  | 'done'
  | 'crashed'
  | 'failed'
  | 'alarming';

/** The expression of each, where it says something else than the colour. */
export const LOOKS: Partial<Record<OngoingState, Look>> = {
  starting: 'info',
  playing: 'ok',
  stopping: 'mute',
  fetching: 'hungry',
  waiting: 'accent',
  done: 'ok',
  alarming: 'warn',
};

/** One thing that goes on, or that waits for the player. */
export interface Ongoing {
  key: string;
  state: OngoingState;
  /** In the top bar, before the mark of the game's loader. */
  label: string;
  loader?: LoaderKey;
  /** In the list: what it is about, and one line about how it stands. */
  title: string;
  line: string;
  since?: string;
  inst?: EnrichedInstance;
  tone: FaceTone;
  /** From 0 to 1, where that can be told. */
  progress?: number;
  /** What there is to say when it is through, if nothing else says so. */
  outcome?: string;
  open: () => void;
}

function ofFault(fault: Fault, version: string): Pick<Ongoing, 'state' | 'label' | 'line' | 'tone' | 'progress'> {
  const { state, mods } = fault;
  if (state.kind === 'searching') {
    const left = state.left.length;
    return {
      state: state.is_paused ? 'waiting' : 'looking',
      label: 'Looking for the mod',
      line: state.is_paused ? 'Looking for the mod, waiting' : `Looking for the mod, ${left} of ${mods} left`,
      tone: 'accent',
      // Every start halves what is left, so the water rises by the same step each time.
      progress: state.step === 'mods' ? 1 - Math.log(Math.max(left, 1)) / Math.log(Math.max(mods, 2)) : 0.95,
    };
  }
  if (state.kind === 'dangerous')
    return { state: 'alarming', label: 'Dangerous mod', line: 'A mod looks dangerous', tone: 'err' };
  if (isCrash(fault)) return { state: 'crashed', label: `${version} crashed`, line: 'Crashed', tone: 'err' };
  const found = state.kind === 'found' || state.kind === 'settings';
  return {
    state: 'done',
    label: found ? 'Found the mod' : 'Search finished',
    line: found ? 'Found the mod that breaks it' : 'The search is finished',
    tone: found ? 'ok' : 'info',
  };
}

function ofSession({ phase, view_model: view }: SessionSnapshot, version: string): Pick<Ongoing, 'state' | 'label'> {
  if (view.playing) return { state: 'playing', label: `Playing ${version}` };
  if (phase === 'starting') return { state: 'starting', label: `Starting ${version}` };
  return { state: 'stopping', label: phase === 'unresolved' ? view.label : `Stopping ${version}` };
}

/** What there is to say while Axial does nothing. */
export const quiet: Ongoing = {
  key: 'quiet',
  state: 'asleep',
  label: 'Nothing going on',
  title: 'Axial',
  line: 'Nothing going on',
  tone: 'mute',
  open: () => {},
};

/** Everything Axial does right now, first what waits for the player, then what gets done. */
export function ongoing(): Ongoing[] {
  const all = instances.value;
  const named = (id: string | null | undefined): EnrichedInstance | undefined => all.find((inst) => inst.id === id);
  const versionOf = (inst: EnrichedInstance): string => inst.version_display.minecraft_label;
  const openInstance = (id: string) => (): void => navigate({ name: 'instance', id });
  const openDownloads = (): void => navigate({ name: 'downloads' });
  const starting: Ongoing[] = [];
  const crashed: Ongoing[] = [];
  const busy: Ongoing[] = [];
  const playing: Ongoing[] = [];
  const finished: Ongoing[] = [];
  const failed: Ongoing[] = [];
  const ahead: Ongoing[] = [];

  const launch = launchState.value;
  if (launch.status === 'preparing' && !launchSessions.value[launch.instanceId]) {
    const inst = named(launch.instanceId);
    starting.push({
      // The game that comes of it goes on under the same key.
      key: `play ${launch.instanceId}`,
      state: 'starting',
      label: `Starting ${inst ? versionOf(inst) : 'Minecraft'}`,
      loader: inst && loaderOf(inst),
      title: inst?.name ?? 'Minecraft',
      line: launch.label,
      inst,
      tone: 'accent',
      open: openInstance(launch.instanceId),
    });
  }
  for (const [id, session] of Object.entries(launchSessions.value)) {
    const inst = named(id);
    if (!inst) continue;
    const isPlaying = launchSessionIsPlaying(session);
    (isPlaying ? playing : starting).push({
      key: `play ${id}`,
      ...ofSession(session, versionOf(inst)),
      loader: loaderOf(inst),
      title: inst.name,
      line: isPlaying ? 'Playing' : launchSessionActivityLabel(session),
      since: isPlaying ? session.launched_at : undefined,
      inst,
      tone: 'accent',
      open: openInstance(id),
    });
  }
  for (const fault of activity.value.faults) {
    const inst = named(fault.instance_id);
    if (!inst) continue;
    const told = ofFault(fault, versionOf(inst));
    (told.state === 'done' ? finished : told.tone === 'err' ? crashed : busy).push({
      key: `fault ${inst.id}`,
      loader: told.state === 'crashed' ? loaderOf(inst) : undefined,
      title: inst.name,
      inst,
      open: openInstance(inst.id),
      ...told,
    });
  }
  const moving = importing.value;
  if (moving?.copying) {
    const all = brought(moving);
    const at = current(all);
    busy.push({
      key: 'import',
      state: 'carrying',
      label: 'Bringing over',
      title: 'Bringing instances over',
      line: `${at} of ${all.length}`,
      tone: 'accent',
      progress: (at - 1) / all.length,
      open: () => navigate({ name: 'import' }),
    });
  }
  const install = activeDownload.value;
  if (install) {
    const isRemoval = install.item.content?.action.kind === 'uninstall';
    const doing = isRemoval ? 'Removing' : 'Downloading';
    busy.push({
      key: 'install',
      state: isRemoval ? 'removing' : 'fetching',
      label: install.pct > 0 ? `${doing} ${install.pct}%` : doing,
      title: install.displayName || install.item.version_id,
      line: install.pct > 0 ? `${install.label}, ${install.pct}%` : install.label,
      tone: 'accent',
      progress: install.pct / 100,
      outcome: isRemoval ? 'Removed' : 'Installed',
      open: openDownloads,
    });
  }
  const queue = downloadQueue.value;
  if (queue.items.length > 0) {
    busy.push({
      key: 'queue',
      state: 'waiting',
      label: queue.view_model.queued_count_label,
      title: queue.view_model.queued_count_label,
      line: queue.view_model.next_label ? `Next: ${queue.view_model.next_label}` : queue.view_model.summary,
      tone: 'mute',
      open: openDownloads,
    });
  }
  for (const failure of downloadFailures.value) {
    const { title, summary, detail, tone } = failure.viewModel;
    failed.push({
      key: `failed ${failure.operationId}`,
      state: 'failed',
      label: tone === 'err' ? 'Install failed' : title,
      title: failure.displayName,
      line: detail || summary,
      tone,
      open: openDownloads,
    });
  }
  const prepared = named(activity.value.preparing);
  if (prepared) {
    ahead.push({
      key: `ahead ${prepared.id}`,
      state: 'ahead',
      label: `Speeding up ${versionOf(prepared)}`,
      loader: loaderOf(prepared),
      title: prepared.name,
      line: 'Making its next start faster',
      inst: prepared,
      tone: 'accent',
      open: openInstance(prepared.id),
    });
  }
  return [...starting, ...crashed, ...failed, ...busy, ...playing, ...finished, ...ahead];
}
