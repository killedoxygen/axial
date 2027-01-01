import { DEFAULT_SKINS } from '../accounts/default-skins';
import { saveConfigPatch } from '../settings/autosave';
import { flushLocalState } from '../app/local-state';
import { offers } from '../app/store';
import {
  accountsNotice,
  accountsSnapshot,
  activeAccount,
  createOfflineAccount,
  refreshAccountsData,
} from '../accounts/state';
import { Music } from '../music/music';
import { launcherSkinAccountKey, setSelectedSkin } from '../accounts/player-skin';
import { config } from '../settings/state';
import { saveLookupSkin, saveProfileSkin } from '../accounts/api';
import type { Choice, Look } from './use-identity';

export interface Preferences {
  music: boolean;
  discord: boolean;
  telemetry: boolean;
}

const MUSIC_VOLUME = 5;

/** Names the Microsoft account whose profile skin becomes the first saved one. */
function profileSeedQuery(): URLSearchParams | null {
  const account = activeAccount();
  return account?.kind === 'microsoft' ? new URLSearchParams({ account_id: account.account_id }) : null;
}

async function selectedSkinFor(look: Look): Promise<string> {
  if (!look.lookup) return `default:${look.id}`;
  try {
    return `saved:${(await saveLookupSkin(look.lookup.username, look.lookup.variant)).texture_key}`;
  } catch (err: unknown) {
    console.warn('Could not save the looked-up skin during onboarding.', err);
    return `default:${DEFAULT_SKINS[0].id}`;
  }
}

async function activateOfflineAccount({ name, look, lookChosen }: Extract<Choice, { kind: 'offline' }>): Promise<void> {
  await refreshAccountsData();
  const snapshot = accountsSnapshot.value;
  if (snapshot.state !== 'ready') throw new Error('Could not load accounts. Try again.');
  const existing = snapshot.accounts.find((account) => account.kind === 'offline' && account.display_name === name);
  // Somebody who is here already is only chosen.
  const selected = await createOfflineAccount(name);
  const account = activeAccount();
  if (!selected || account?.kind !== 'offline' || account.display_name !== name) {
    throw new Error(accountsNotice.value ?? 'Could not select the offline account. Try again.');
  }
  if (lookChosen || !existing) {
    setSelectedSkin(await selectedSkinFor(look), launcherSkinAccountKey(account.account_id));
  }
}

export async function finishOnboarding(choice: Choice, preferences: Preferences): Promise<void> {
  const seed = choice.kind === 'microsoft' ? profileSeedQuery() : null;
  if (choice.kind === 'offline') await activateOfflineAccount(choice);
  await flushLocalState();
  const patch = {
    onboarding_done: true,
    music_enabled: preferences.music,
    music_volume: MUSIC_VOLUME,
    ...(offers.value.telemetry && { telemetry_enabled: preferences.telemetry }),
    ...(offers.value.discord && { discord_rpc_enabled: preferences.discord, discord_rpc_onboarding_seen: true }),
  };
  try {
    await saveConfigPatch(patch);
  } catch (error) {
    // After a lost answer the settings were read again, so this shows whether
    // the change was saved.
    const saved = config.value;
    if (!saved || (Object.keys(patch) as (keyof typeof patch)[]).some((key) => saved[key] !== patch[key])) throw error;
  }
  if (seed) {
    try {
      await saveProfileSkin(seed);
    } catch (err: unknown) {
      console.warn('Could not seed profile skin after onboarding Microsoft sign-in.', err);
    }
  }
  Music.applyConfig({ music_enabled: preferences.music, music_volume: MUSIC_VOLUME });
}
