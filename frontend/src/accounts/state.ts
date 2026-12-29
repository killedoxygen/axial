import { signal } from '@preact/signals';
import { isApiError } from '../platform/transport';
import { signInWithMicrosoft } from '../platform/native';
import { promptNewPlayerName, promptPlayerName } from './player-name';
import { forgetAccountSkin, moveAccountSkin } from './player-skin';
import { toast } from '../app/toast';
import { showOnboardingOverlay } from '../app/route';
import { showConfirm } from '../ui/Dialog';
import * as accountsApi from './api';
import { boundedMessage } from './api';
import type { AccountListResponse } from '../generated/AccountListResponse';
import type { AccountView } from '../generated/AccountView';
import { accountsSnapshot, type AccountsSnapshot } from './snapshot';
export { accountsSnapshot, activeAccount, type AccountsSnapshot } from './snapshot';

export type AccountsOpKind = 'select' | 'create-offline' | 'rename-offline' | 'remove' | 'refresh' | 'sync' | 'sign-in';

export const accountsOp = signal<AccountsOpKind | null>(null);
export const accountsNotice = signal<string | null>(null);

let accountsRequestId = 0;
let accountsRefresh: Promise<void> | null = null;

export function microsoftSignInAvailable(snapshot = accountsSnapshot.value): boolean {
  return snapshot.state === 'ready' && snapshot.signInAvailable;
}

export function refreshAccountsData(): Promise<void> {
  if (accountsRefresh) return accountsRefresh;
  const requestId = ++accountsRequestId;
  const pending = readAccountsData(requestId).finally(() => {
    if (accountsRefresh === pending) accountsRefresh = null;
  });
  accountsRefresh = pending;
  return pending;
}

async function readAccountsData(requestId: number): Promise<void> {
  // A read that fails takes the commands away, never the accounts already known: the shell keeps showing who
  // is playing.
  const list = await accountsApi.listAccounts().catch(() => null);
  // A command that finished meanwhile knows better.
  if (requestId !== accountsRequestId) return;
  accountsSnapshot.value = list ? ready(list) : { ...accountsSnapshot.value, state: 'unavailable' };
}

function ready(list: AccountListResponse): AccountsSnapshot {
  return { state: 'ready', accounts: list.accounts, signInAvailable: list.sign_in_available };
}

/** Whatever is being read right now is older than what comes next. */
function forgetReads(): void {
  accountsRequestId += 1;
  accountsRefresh = null;
}

function accountsErrorText(error: unknown, fallback: string): string {
  if (isApiError(error) || error instanceof Error) return boundedMessage(error.message, fallback);
  return fallback;
}

/**
 * Runs one account command, which answers with the accounts as it left them, or with null when the player thinks
 * better of it. When the answer gets lost the accounts are read instead; a command is never repeated.
 */
async function runAccountsOp(
  kind: AccountsOpKind,
  command: () => Promise<AccountListResponse | null>,
  done: string | ((list: AccountListResponse) => string),
  fallbackError: string,
): Promise<boolean> {
  if (accountsOp.value) return false;
  accountsOp.value = kind;
  accountsNotice.value = null;
  try {
    const list = await command();
    if (!list) return false;
    forgetReads();
    accountsSnapshot.value = ready(list);
    const message = typeof done === 'string' ? done : done(list);
    if (message && !showOnboardingOverlay.value) toast(message);
    return true;
  } catch (err: unknown) {
    accountsNotice.value = accountsErrorText(err, fallbackError);
    forgetReads();
    await refreshAccountsData();
    return false;
  } finally {
    accountsOp.value = null;
  }
}

export async function selectAccount(account: AccountView): Promise<boolean> {
  if (accountsOp.value) return false;
  if (account.active) return true;
  return runAccountsOp(
    'select',
    () => accountsApi.selectAccount(account.account_id),
    // Every switcher shows who is played as.
    '',
    'Could not switch the account. Try again.',
  );
}

/** Adds an offline account and selects it; asks for its name when none is given. */
export function createOfflineAccount(username?: string): Promise<boolean> {
  const known = accountsSnapshot.value.accounts.length;
  return runAccountsOp(
    'create-offline',
    async () => {
      const name = username ?? (await promptNewPlayerName());
      return name ? accountsApi.createOfflineAccount(name) : null;
    },
    (list) =>
      list.accounts.length > known ? 'Offline account added' : 'You already had this account. It is selected now.',
    'Could not add the offline account. Try again.',
  );
}

/** Renames an offline account. That gives it a new id, so its chosen look moves with it. */
export function renameOfflineAccount(account: AccountView): Promise<boolean> {
  return runAccountsOp(
    'rename-offline',
    async () => {
      const name = await promptPlayerName(account.display_name);
      if (!name) return null;
      const list = await accountsApi.renameOfflineAccount(account.account_id, name);
      const renamed = list.accounts.find((item) => item.kind === 'offline' && item.display_name === name);
      if (renamed) moveAccountSkin(account.account_id, renamed.account_id);
      return list;
    },
    'Account renamed',
    'Could not rename the account. Try again.',
  );
}

export async function removeAccount(account: AccountView): Promise<void> {
  const actionText = account.kind === 'microsoft' && account.active ? 'Sign out' : 'Remove';
  await runAccountsOp(
    'remove',
    async () => {
      const ok = await showConfirm(`${actionText} ${account.display_name} from Axial?`, {
        title: actionText === 'Sign out' ? 'Sign out' : 'Remove account',
        destructive: true,
        confirmText: actionText,
      });
      if (!ok) return null;
      const list = await accountsApi.removeAccount(account.account_id);
      forgetAccountSkin(account.account_id);
      return list;
    },
    'Account removed',
    'Could not remove the account. Try again.',
  );
}

export async function refreshMicrosoftSignIn(account: AccountView): Promise<void> {
  await runAccountsOp(
    'refresh',
    () => accountsApi.refreshMicrosoftSignIn(account.account_id),
    'Microsoft sign-in renewed',
    'Could not renew the Microsoft sign-in. Try again.',
  );
}

export async function syncMinecraftProfile(account: AccountView): Promise<void> {
  await runAccountsOp(
    'sync',
    () => accountsApi.syncMinecraftProfile(account.account_id),
    'Minecraft profile synced',
    'Could not sync the Minecraft profile. Try again.',
  );
}

/** Whether somebody signed in; the window can be closed instead. */
export async function signInWithMicrosoftAccount(): Promise<boolean> {
  if (!microsoftSignInAvailable()) return false;
  return runAccountsOp(
    'sign-in',
    async () => {
      if (!(await signInWithMicrosoft())) return null;
      const list = await accountsApi.listAccounts();
      const active = list.accounts.find((account) => account.active);
      if (!active?.online_mode_ready) {
        throw new Error('Microsoft sign-in completed, but account state is unavailable.');
      }
      return list;
    },
    'Microsoft account verified. Online launch is ready.',
    'Microsoft sign-in could not be completed.',
  );
}
