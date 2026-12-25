import { signal } from '@preact/signals';
import type { SessionNotice } from '../generated/SessionNotice';
import type { SessionSnapshot } from '../generated/SessionSnapshot';

/** What a click on Play waits for: until the game shows up among the sessions. */
export type LaunchState = { status: 'idle' } | { status: 'preparing'; instanceId: string; label: string };

export const launchState = signal<LaunchState>({ status: 'idle' });
/** The game of each instance that has one, from its start until it has ended. */
export const launchSessions = signal<Record<string, SessionSnapshot>>({});
export const launchNotices = signal<Record<string, SessionNotice>>({});

export function setLaunchNotice(instanceId: string, notice: SessionNotice): void {
  launchNotices.value = { ...launchNotices.value, [instanceId]: notice };
}

export function clearLaunchNotice(instanceId: string): void {
  if (!launchNotices.value[instanceId]) return;
  const next = { ...launchNotices.value };
  delete next[instanceId];
  launchNotices.value = next;
}
