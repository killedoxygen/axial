import type { InstallQueueNoticeViewModel } from '../generated/InstallQueueNoticeViewModel';

export function installQueueNoticePresentation(notice: InstallQueueNoticeViewModel | null | undefined) {
  const message = notice?.message.trim();
  if (!notice || !message) return null;
  return { message, tone: notice.tone, detail: notice.detail?.trim() || undefined };
}
