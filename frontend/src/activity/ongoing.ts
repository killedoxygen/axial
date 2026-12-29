import { navigate } from '../app/route';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { Fault } from '../generated/Fault';
import type { InterfaceRoute } from '../app/local-state';
import { brought, current, importing } from '../import/state';
import { activeDownload, downloadFailures, downloadQueue } from '../install/queue';
import { instanceInstallStatus } from '../install/status';
import { instances } from '../instances/state';
import { launchSessionActivityLabel, launchSessionIsPlaying } from '../launch/presenters';
import { launchSessions, launchState } from '../launch/state';
import type { FaceTone } from '../ui/Face';
import { activity, isCrash } from './state';

/** How the face carries itself: `work` breathes, `start` hurries, `look` searches, `rest` holds still. */
type Mood = 'work' | 'start' | 'look' | 'rest';

/** One thing that goes on, or that waits for the player. */
export interface Ongoing {
  key: string;
  /** In the top bar. */
  label: string;
  /** In the list: what it is about, and one line about how it stands. */
  title: string;
  line: string;
  since?: string;
  inst?: EnrichedInstance;
  tone: FaceTone;
  look?: FaceTone;
  mood: Mood;
  /** From 0 to 1, where that can be told. */
  progress?: number;
  /** The open page tells it already. */
  isHere: boolean;
  /** Nobody asked for it, so it does not stay in the way. */
  isQuiet?: boolean;
  open: () => void;
}

function ofFault(fault: Fault, inst: EnrichedInstance): Pick<Ongoing, 'label' | 'line' | 'tone' | 'mood' | 'progress'> {
  const { state, mods } = fault;
  if (state.kind === 'searching') {
    const left = state.left.length;
    return {
      label: 'Looking for the mod',
      line: state.is_paused ? 'Looking for the mod, waiting' : `Looking for the mod, ${left} of ${mods} left`,
      tone: 'accent',
      mood: state.is_paused ? 'rest' : 'look',
      // Every start halves what is left, so the water rises by the same step each time.
      progress: state.step === 'mods' ? 1 - Math.log(Math.max(left, 1)) / Math.log(Math.max(mods, 2)) : 0.95,
    };
  }
  if (state.kind === 'dangerous')
    return { label: 'Dangerous mod', line: 'A mod looks dangerous', tone: 'err', mood: 'rest' };
  if (isCrash(fault)) return { label: `${inst.name} crashed`, line: 'Crashed', tone: 'err', mood: 'rest' };
  const found = state.kind === 'found' || state.kind === 'settings';
  return {
    label: found ? 'Found the mod' : 'Search finished',
    line: found ? 'Found the mod that breaks it' : 'The search is finished',
    tone: found ? 'ok' : 'info',
    mood: 'rest',
  };
}

/** Everything Axial does right now, first what waits for the player, then what gets done. */
export function ongoing(page: InterfaceRoute): Ongoing[] {
  const all = instances.value;
  const named = (id: string | null | undefined): EnrichedInstance | undefined => all.find((inst) => inst.id === id);
  const here = page.name === 'instance' ? named(page.id) : undefined;
  const local = here?.launch_action.primary_action === 'install' ? instanceInstallStatus(here) : null;
  const inDownloads = page.name === 'downloads';
  const openInstance = (id: string) => (): void => navigate({ name: 'instance', id });
  const openDownloads = (): void => navigate({ name: 'downloads' });
  const starting: Ongoing[] = [];
  const crashed: Ongoing[] = [];
  const busy: Ongoing[] = [];
  const playing: Ongoing[] = [];
  const finished: Ongoing[] = [];
  const failed: Ongoing[] = [];
  const quiet: Ongoing[] = [];

  const launch = launchState.value;
  if (launch.status === 'preparing') {
    const inst = named(launch.instanceId);
    starting.push({
      key: 'launch',
      label: launch.label,
      title: inst?.name ?? 'Minecraft',
      line: launch.label,
      inst,
      tone: 'accent',
      look: 'info',
      mood: 'start',
      isHere: inst !== undefined && inst === here,
      open: openInstance(launch.instanceId),
    });
  }
  for (const [id, session] of Object.entries(launchSessions.value)) {
    const inst = named(id);
    if (!inst) continue;
    const isPlaying = launchSessionIsPlaying(session);
    const label = launchSessionActivityLabel(session);
    (isPlaying ? playing : starting).push({
      key: `play ${id}`,
      label,
      title: inst.name,
      line: label,
      since: isPlaying ? session.launched_at : undefined,
      inst,
      tone: 'accent',
      look: isPlaying ? 'ok' : 'info',
      // A game that runs gets the whole machine.
      mood: isPlaying ? 'rest' : 'start',
      isHere: inst === here,
      open: openInstance(id),
    });
  }
  for (const fault of activity.value.faults) {
    const inst = named(fault.instance_id);
    if (!inst) continue;
    (fault.state.kind === 'searching' ? busy : isCrash(fault) ? crashed : finished).push({
      key: `fault ${inst.id}`,
      title: inst.name,
      inst,
      isHere: inst === here,
      open: openInstance(inst.id),
      ...ofFault(fault, inst),
    });
  }
  const moving = importing.value;
  if (moving?.copying) {
    const all = brought(moving);
    const at = current(all);
    busy.push({
      key: 'import',
      label: 'Bringing over',
      title: 'Bringing instances over',
      line: `${at} of ${all.length}`,
      tone: 'accent',
      mood: 'work',
      progress: (at - 1) / all.length,
      isHere: page.name === 'import',
      open: () => navigate({ name: 'import' }),
    });
  }
  const install = activeDownload.value;
  if (install) {
    const doing = install.item.content?.action.kind === 'uninstall' ? 'Removing' : 'Downloading';
    busy.push({
      key: 'install',
      label: install.pct > 0 ? `${doing} ${install.pct}%` : doing,
      title: install.displayName || install.item.version_id,
      line: install.pct > 0 ? `${install.label}, ${install.pct}%` : install.label,
      tone: 'accent',
      mood: 'work',
      progress: install.pct / 100,
      isHere: inDownloads || local?.state === 'active',
      open: openDownloads,
    });
  }
  const queue = downloadQueue.value;
  if (queue.items.length > 0) {
    busy.push({
      key: 'queue',
      label: queue.view_model.status_label,
      title: queue.view_model.queued_count_label,
      line: queue.view_model.next_label ? `Next: ${queue.view_model.next_label}` : queue.view_model.summary,
      tone: 'mute',
      mood: 'rest',
      isHere: inDownloads || (local?.state === 'queued' && queue.items.length === 1),
      open: openDownloads,
    });
  }
  for (const failure of downloadFailures.value) {
    const { title, summary, detail, tone } = failure.viewModel;
    failed.push({
      key: `failed ${failure.operationId}`,
      label: tone === 'err' ? 'Install failed' : title,
      title: failure.displayName,
      line: detail || summary,
      tone,
      mood: 'rest',
      isHere: inDownloads || local?.failure?.operationId === failure.operationId,
      open: openDownloads,
    });
  }
  const prepared = named(activity.value.preparing);
  if (prepared) {
    quiet.push({
      key: `ahead ${prepared.id}`,
      label: 'Speeding up the next start',
      title: prepared.name,
      line: 'Making its next start faster',
      inst: prepared,
      tone: 'accent',
      mood: 'work',
      isHere: false,
      isQuiet: true,
      open: openInstance(prepared.id),
    });
  }
  return [...starting, ...crashed, ...failed, ...busy, ...playing, ...finished, ...quiet];
}
