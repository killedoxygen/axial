import { signal } from '@preact/signals';
import type { Tone } from '../generated/Tone';
import { appendLog } from './log';

export interface ToastAction {
  label: string;
  run: () => void;
  primary?: boolean;
  title?: string;
}

interface ToastOptions {
  detail?: string;
  actions?: ToastAction[];
  duration?: number;
}

export interface ToastItem extends ToastOptions {
  id: number;
  message: string;
  tone: Tone;
}

export const toasts = signal<ToastItem[]>([]);
let nextToastId = 1;

export function dismissToast(id: number): void {
  toasts.value = toasts.peek().filter((item) => item.id !== id);
}

export function toast(message: string, tone: Tone = 'ok', options: ToastOptions = {}): number {
  const list = toasts.peek();
  // Only plain messages can share a slot. Identical action labels can belong to different operations.
  const repeat =
    !options.actions &&
    list.find(
      (item) => !item.actions && item.tone === tone && item.message === message && item.detail === options.detail,
    );
  const item = { id: repeat ? repeat.id : nextToastId++, message, tone, ...options };
  toasts.value = repeat ? list.map((old) => (old === repeat ? item : old)) : [...list, item];
  return item.id;
}

export function showError(msg: string): void {
  appendLog('stderr', `ERROR: ${msg}`);
  toast(msg, 'err');
}

export function errMessage(err: unknown): string {
  if (err instanceof Error && err.message) return err.message;
  if (typeof err === 'string') return err;
  return 'Unknown error';
}
