import { request } from '../platform/transport';
import type { LaunchIntentView } from '../generated/LaunchIntentView';
import type { QuickPlay } from '../generated/QuickPlay';
import type { LaunchRequest } from '../generated/LaunchRequest';
import type { LogEntry } from '../generated/LogEntry';
import type { SessionLogsResponse } from '../generated/SessionLogsResponse';
import type { SessionSnapshot } from '../generated/SessionSnapshot';

const session = (id: string): string => `/launch/${encodeURIComponent(id)}`;

export function recentDestinations(id: string, version: string): Promise<QuickPlay[]> {
  return request('GET', '/launch/' + encodeURIComponent(id) + '/destinations?version=' + encodeURIComponent(version));
}

export function warmLaunch(id: string): Promise<number | null> {
  return request('POST', `/launch/prepare/${encodeURIComponent(id)}`);
}

export function launch(body: LaunchRequest): Promise<SessionSnapshot> {
  return request('POST', '/launch', body);
}

export function launchIntent(intentKey: string): Promise<LaunchIntentView> {
  return request('GET', `/launch/intents/${encodeURIComponent(intentKey)}`);
}

export function stopSession(sessionId: string): Promise<void> {
  return request('POST', `${session(sessionId)}/kill`);
}

export async function sessionLogs(sessionId: string): Promise<LogEntry[]> {
  return (await request<SessionLogsResponse>('GET', `${session(sessionId)}/logs`)).entries;
}
