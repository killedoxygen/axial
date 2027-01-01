import type { CreateResultView } from '../generated/CreateResultView';

export function createResultToastMessage(view: CreateResultView): string {
  return [view.summary, view.detail].filter(Boolean).join(' ');
}
