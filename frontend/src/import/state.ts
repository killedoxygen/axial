import { signal } from '@preact/signals';
import { navigate, route } from '../app/route';
import { errMessage, toast } from '../app/toast';
import { refreshInstallQueue } from '../install/queue';
import { plural } from '../ui/format';
import { chooseImportFolder, importState, lookForInstances, startImport, stopImport } from './api';
import type { ImportInstance } from '../generated/ImportInstance';
import type { ImportState } from '../generated/ImportState';

/** What other launchers have here, and how far bringing it over is. Absent until the page asks. */
export const importing = signal<ImportState | null>(null);

const is =
  (...states: ImportInstance['progress']['state'][]) =>
  ({ progress }: ImportInstance): boolean =>
    states.includes(progress.state);

/** The instances of the running or the last import, in the order they are brought over. */
export const brought = (state: ImportState): ImportInstance[] => state.instances.filter((one) => !is('none')(one));
export const cameOver = is('done');
export const stayedBehind = is('failed', 'stopped');

/** Which of them it is at, counted from one. */
export const current = (all: ImportInstance[]): number =>
  Math.min(all.filter((one) => cameOver(one) || stayedBehind(one)).length + 1, all.length);

let following = false;

/** Keeps up with a search or an import until it ends, wherever the player goes meanwhile. */
async function follow(): Promise<void> {
  if (following) return;
  following = true;
  while (importing.value?.looking || importing.value?.copying) {
    await new Promise((resolve) => window.setTimeout(resolve, 300));
    await importState().then(take, () => undefined);
  }
  following = false;
}

function take(next: ImportState): void {
  const last = importing.value;
  importing.value = next;
  const count = (state: ImportState | null): number => state?.instances.filter(cameOver).length ?? 0;
  if (count(next) > count(last)) {
    void refreshInstallQueue({ connectActive: true, requireInstalledState: true }).catch(() => undefined);
  }
  if (last?.copying && !next.copying && route.value.name !== 'import') announce(next);
  void follow();
}

function announce(state: ImportState): void {
  const failed = brought(state).filter(stayedBehind).length;
  const came = state.instances.filter(cameOver).length;
  toast(outcome(came, failed), failed ? 'warn' : 'ok', {
    actions: [{ label: 'Show', run: () => navigate({ name: 'import' }) }],
  });
}

export function outcome(came: number, failed: number): string {
  if (!failed) return `${plural(came, 'instance', 'instances')} came over`;
  return came ? `${came} came over, ${failed} didn't` : `${plural(failed, 'instance', 'instances')} didn't come over`;
}

async function ask(request: Promise<ImportState>): Promise<void> {
  try {
    take(await request);
  } catch (error) {
    toast(errMessage(error), 'err');
    // The answer may be lost or the list outdated: what counts is how it stands now.
    await importState().then(take, () => undefined);
  }
}

/** Picks up what is running or was brought over, or looks what there is. */
export async function openImport(): Promise<void> {
  await importState().then(take, () => undefined);
  const state = importing.value;
  if (!state?.looking && !state?.copying && !(state && brought(state).length)) await look();
}

export const look = (): Promise<void> => ask(lookForInstances());
export const stop = (): Promise<void> => ask(stopImport());

export async function lookInFolder(): Promise<void> {
  try {
    if (await chooseImportFolder()) take(await importState());
  } catch (error) {
    toast(errMessage(error), 'err');
  }
}

let keepArguments = false;

export function bringOver(ids: number[], ownArguments = keepArguments): Promise<void> {
  keepArguments = ownArguments;
  return ask(startImport({ ids, java_arguments: ownArguments }));
}
