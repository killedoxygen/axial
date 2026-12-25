import { signal } from '@preact/signals';
import { navigate, route } from '../app/route';
import { errMessage, toast } from '../app/toast';
import { plural } from '../ui/format';
import { chooseImportFolder, lookForInstances, startImport, stopImport } from './api';
import type { ImportInstance } from '../generated/ImportInstance';
import type { ImportState } from '../generated/ImportState';

/** What other launchers have here, and how far bringing it over is. Null before the first look. */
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

export function receiveImport(next: ImportState | null): void {
  const last = importing.value;
  importing.value = next;
  if (last?.copying && next && !next.copying && route.value.name !== 'import') announce(next);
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

async function ask(request: Promise<unknown>): Promise<void> {
  try {
    await request;
  } catch (error) {
    toast(errMessage(error), 'err');
  }
}

/** Shows what is running or was brought over, or looks what there is. */
export async function openImport(): Promise<void> {
  const state = importing.value;
  if (!state?.looking && !state?.copying && !(state && brought(state).length)) await look();
}

export const look = (): Promise<void> => ask(lookForInstances());
export const stop = (): Promise<void> => ask(stopImport());
export const lookInFolder = (): Promise<void> => ask(chooseImportFolder());

let keepArguments = false;

export function bringOver(ids: number[], ownArguments = keepArguments): Promise<void> {
  keepArguments = ownArguments;
  return ask(startImport({ ids, java_arguments: ownArguments }));
}
