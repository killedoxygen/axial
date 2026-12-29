import type { JSX } from 'preact';
import { useEffect } from 'preact/hooks';
import { accountsNotice, accountsSnapshot, activeAccount, refreshAccountsData } from './state';
import { setWardrobeContext, wardrobeData } from './wardrobe-state';
import { FALLBACK_SKIN_ACCOUNT_KEY, launcherSkinAccountKey } from './player-skin';
import { AccountPicker } from './AccountPicker';
import { ACCOUNTS_UNAVAILABLE } from './account-rows';
import { Wardrobe } from './Wardrobe';

/** The accounts on the page's first line, and under it the wardrobe, which shows the one being played as. */
export function AccountsView(): JSX.Element {
  const snapshot = accountsSnapshot.value;
  const active = activeAccount(snapshot);
  const account = active?.kind === 'microsoft' ? active : null;
  const accountKey = active ? launcherSkinAccountKey(active.account_id) : FALLBACK_SKIN_ACCOUNT_KEY;
  const skinActionsEnabled = snapshot.state === 'ready' && active?.skin_action.enabled === true;

  useEffect(() => {
    void refreshAccountsData();
  }, []);

  useEffect(() => {
    setWardrobeContext({ accountKey, selectionRevision: snapshot.selection_revision, skinActionsEnabled, account });
  }, [accountKey, snapshot.selection_revision, skinActionsEnabled, account, wardrobeData.value]);

  return (
    <div class="cp-view-page cp-accounts-page">
      <AccountPicker />
      <Wardrobe
        accountsProblem={accountsNotice.value ?? (snapshot.state === 'unavailable' ? ACCOUNTS_UNAVAILABLE : null)}
      />
    </div>
  );
}
