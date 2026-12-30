import { isApiError } from '../platform/transport';
import { Sound } from '../app/sound';
import { Music } from '../music/music';
import { openAccountSwitcher, route } from '../app/route';
import { errMessage, showError } from '../app/toast';
import { instances, selectedInstance, selectInstance, updateInstanceInList } from '../instances/state';
import { flushEdits } from '../settings/autosave';
import { launchActionOf } from './action';
import { clearLaunchNotice, launchSessions, launchState, setLaunchNotice } from './state';
import { launch, launchIntent, stopSession, warmLaunch } from './api';
import type { EnrichedInstance } from '../generated/EnrichedInstance';
import type { LaunchError } from '../generated/LaunchError';
import type { LaunchRequest } from '../generated/LaunchRequest';
import type { QuickPlay } from '../generated/QuickPlay';
import type { SessionSnapshot } from '../generated/SessionSnapshot';

let latest: SessionSnapshot[] = [];
/** The sessions that this window asked for, until their game plays or ends. */
const asked = new Set<string>();

export function receiveSessions(sessions: SessionSnapshot[]): void {
  latest = sessions;
  const before = launchSessions.value;
  const now: Record<string, SessionSnapshot> = {};
  let crashed = false;
  for (const session of sessions) {
    const { instance_id: id, session_id: sessionId, view_model: view, notice } = session;
    const known = before[id]?.session_id === sessionId ? before[id] : undefined;
    // One that had ended before anyone here knew it has nothing left to say.
    if (view.terminal && !known && !asked.has(sessionId)) continue;
    if (notice?.message !== known?.notice?.message) {
      if (notice) setLaunchNotice(id, notice);
      else clearLaunchNotice(id);
    }
    if (view.playing) markPlayed(session);
    if (view.playing && asked.has(sessionId)) Sound.ui('ready');
    if (view.terminal && notice?.tone === 'err') crashed = true;
    if (view.playing || view.terminal) asked.delete(sessionId);
    if (!view.terminal) now[id] = session;
    if (isPreparing(id)) launchState.value = { status: 'idle' };
  }
  const had = Object.keys(before).length > 0;
  const has = Object.keys(now).length > 0;
  launchSessions.value = now;
  if (crashed) Sound.ui('crash');
  if (has && !had) Music.suppress();
  if (had && !has) Music.unsuppress();
}

function markPlayed({ instance_id: id, launched_at: since }: SessionSnapshot): void {
  const instance = instances.value.find((instance) => instance.id === id);
  if (instance && (!instance.last_played_at || Date.parse(instance.last_played_at) < Date.parse(since)))
    updateInstanceInList({ ...instance, last_played_at: since });
}

function isPreparing(instanceId: string): boolean {
  return launchState.value.status === 'preparing' && launchState.value.instanceId === instanceId;
}

/** Ignore brief selections and never publish a speculative readiness result. */
export function warmGame(instanceId?: string): (() => void) | undefined {
  if (!instanceId) return;
  let disposed = false;
  const selectionDelay = 150;
  let retried = false;
  const resume = (): void => {
    if (document.hidden) return;
    document.removeEventListener('visibilitychange', resume);
    timer = window.setTimeout(attempt, selectionDelay);
  };
  const attempt = async (): Promise<void> => {
    if (disposed || launchState.value.status === 'preparing' || Object.keys(launchSessions.value).length) return;
    if (document.hidden) {
      document.addEventListener('visibilitychange', resume);
      return;
    }
    const delay = await warmLaunch(instanceId).catch(() => null);
    if (!disposed && !retried && delay !== null) {
      retried = true;
      timer = window.setTimeout(attempt, delay);
    }
  };
  let timer = window.setTimeout(attempt, selectionDelay);
  return () => {
    disposed = true;
    document.removeEventListener('visibilitychange', resume);
    window.clearTimeout(timer);
  };
}

export async function quickPlay(instance: EnrichedInstance, target: QuickPlay): Promise<void> {
  const current = instances.value.find((row) => row.id === instance.id);
  if (!current || current.version_id !== instance.version_id || current.revision !== instance.revision) {
    showError('The instance changed. Choose the destination again.');
    return;
  }
  await startGame(instance.id, target);
}

export function launchGame(instanceId?: string): Promise<void> {
  return startGame(instanceId);
}

async function startGame(instanceId?: string, target?: QuickPlay): Promise<void> {
  const clicked = Date.now();
  const started = globalThis.performance?.now();
  if (instanceId !== undefined) selectInstance(instanceId);
  const inst = selectedInstance.value;
  if (!inst) return;
  const action = launchActionOf(inst);
  if (action.primary_action !== 'launch' || (target && !action.quick_play)) return;
  const measure = (name: string): void => {
    if (started === undefined || !globalThis.performance?.measure) return;
    try {
      performance.clearMeasures(name);
      performance.measure(name, { start: started });
    } catch {
      // Older webviews may lack the start-time overload.
    }
  };
  measure('axial.play.readiness');
  if (launchSessions.value[inst.id] || launchState.value.status === 'preparing') return;

  const say = (label: string): void => {
    launchState.value = { status: 'preparing', instanceId: inst.id, label };
  };
  clearLaunchNotice(inst.id);
  say('Starting launch');
  // Measure the first rendering opportunity separately from saving and IPC.
  if (started !== undefined && typeof window.requestAnimationFrame === 'function') {
    window.requestAnimationFrame(() => measure('axial.play.feedback'));
  }

  try {
    if (!(await flushEdits())) throw new Error('Could not save settings. Check your changes before launching.');
    say('Requesting launch');
    const sessionId = await requestLaunch(
      {
        instance_id: inst.id,
        ...(target && { quick_play: target, version_id: inst.version_id }),
        intent_key: crypto.randomUUID(),
        client_started_at_ms: clicked,
      },
      () => say('Checking launch status'),
    );
    asked.add(sessionId);
    // Its game may have shown up before this answer.
    receiveSessions(latest);
  } catch (error) {
    if (isPreparing(inst.id)) launchState.value = { status: 'idle' };
    const refusal = refusalOf(error);
    if (refusal === 'no_account') openAccountSwitcher(errMessage(error));
    // The page of the instance says it itself, with what can be done about it.
    else if (refusal !== 'dangerous_mods' || !isOpen(inst.id)) showError(errMessage(error));
  }
}

function isOpen(instanceId: string): boolean {
  const page = route.value;
  return page.name === 'instance' && page.id === instanceId;
}

/** Why the backend refused a launch. */
function refusalOf(error: unknown): LaunchError | undefined {
  return (error as { payload?: { code?: LaunchError } }).payload?.code;
}

/** A launch is requested once. When the answer gets lost, what became of the request is asked for. */
async function requestLaunch(request: LaunchRequest & { intent_key: string }, onLost: () => void): Promise<string> {
  try {
    return (await launch(request)).session_id;
  } catch (error) {
    if (isApiError(error)) throw error;
  }
  showError('The launch response was interrupted. Checking whether the launch was accepted.');
  onLost();
  for (;;) {
    const intent = await launchIntent(request.intent_key).catch((error: unknown) => {
      if (isApiError(error) && error.status === 404) throw new Error('The launch request got lost. Try again.');
      return null;
    });
    if (intent?.state === 'accepted') return intent.session.session_id;
    if (intent?.state === 'rejected') throw Object.assign(new Error(intent.error), { payload: intent });
    await new Promise((resolve) => window.setTimeout(resolve, 1000));
  }
}

export async function killGame(instanceId: string): Promise<void> {
  selectInstance(instanceId);
  const session = launchSessions.value[instanceId];
  if (!session?.view_model.can_stop || session.phase === 'stopping') return;
  try {
    await stopSession(session.session_id);
  } catch (error) {
    showError(
      isApiError(error)
        ? `Stop request was refused: ${errMessage(error)}`
        : 'The stop response was interrupted. Watching the current game status.',
    );
  }
}
