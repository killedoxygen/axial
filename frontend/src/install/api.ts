import { request } from '../platform/transport';
import type { InstallAccepted } from '../generated/InstallAccepted';
import type { InstallQueueRequest } from '../generated/InstallQueueRequest';

export function enqueueInstall(body: InstallQueueRequest, options: { retry?: boolean } = {}): Promise<InstallAccepted> {
  return request('POST', options.retry ? '/install/queue/retry' : '/install/queue', body);
}

export function removeQueued(queueId: string): Promise<InstallAccepted> {
  return request('DELETE', `/install/queue/${encodeURIComponent(queueId)}`);
}

/** Dismisses a retained failure. */
export function dismissFailure(operationId: string): Promise<InstallAccepted> {
  return request('DELETE', `/install/queue/failures/${encodeURIComponent(operationId)}`);
}
