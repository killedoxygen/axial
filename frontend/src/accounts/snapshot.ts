import { signal } from '@preact/signals';
import type { AccountView } from '../generated/AccountView';

export interface AccountsSnapshot {
  state: 'loading' | 'ready' | 'unavailable';
  accounts: AccountView[];
  /** Whether this build can open the Microsoft sign-in window. */
  signInAvailable: boolean;
}

// Kept apart from the commands so `player-skin` can observe it without importing them back.
export const accountsSnapshot = signal<AccountsSnapshot>({ state: 'loading', accounts: [], signInAvailable: false });

/** Who plays when a game starts. */
export function activeAccount(snapshot = accountsSnapshot.value): AccountView | null {
  return snapshot.accounts.find((account) => account.active) ?? null;
}

/** Nobody is signed in with Microsoft, so a skin chosen here never reaches the game. */
export function playsOffline(snapshot = accountsSnapshot.value): boolean {
  return snapshot.state === 'ready' && activeAccount(snapshot)?.kind !== 'microsoft';
}
