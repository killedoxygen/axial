import { signal } from '@preact/signals';
import type { ApplicationStatus } from '../generated/ApplicationStatus';

export const devMode = signal(false);
export const bootstrapState = signal<'loading' | 'ready' | 'error'>('loading');
/** The boot screen is clearing, or has: what is under it can begin. */
export const bootCleared = signal(false);
/** Why startup has not finished; `connected` says that the backend answered. */
export const bootstrapError = signal<{ connected: boolean; message: string } | null>(null);
export const appVersion = signal('');
/** What this build can do. A switch for anything else isn't shown. */
export const offers = signal<Pick<ApplicationStatus, 'discord' | 'telemetry'>>({ discord: false, telemetry: false });
