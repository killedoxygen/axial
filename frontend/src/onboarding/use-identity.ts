import { useEffect, useLayoutEffect, useState } from 'preact/hooks';
import { DEFAULT_SKINS } from '../accounts/default-skins';
import {
  accountsNotice,
  accountsOp,
  accountsSnapshot,
  activeAccount,
  microsoftSignInAvailable,
  refreshAccountsData,
  signInWithMicrosoftAccount,
} from '../accounts/state';
import { clampPlayerNameInput, validateUsername, USERNAME_MIN_LEN, USERNAME_PATTERN } from '../accounts/player-name';
import { profileSkinTextureSrc } from '../accounts/player-skin';
import { lookupMinecraftSkin, lookupSkinFileUrl } from '../accounts/api';
import type { UsernameProfile } from '../generated/UsernameProfile';
import { readPortrait, type Pixel } from './portrait';

const LOOKUP_DELAY_MS = 450;
const OWN_LOOK = 'own';

export interface Look {
  id: string;
  name: string;
  src: string;
  /** Set when the look is the skin of the Minecraft player with the typed name. */
  lookup?: UsernameProfile;
}

export type Choice =
  | { kind: 'microsoft' }
  /** `lookChosen` is false while the look is only the automatic suggestion. */
  | { kind: 'offline'; name: string; look: Look; lookChosen: boolean };

export type IdentityView = 'waiting' | 'signed-in' | 'offline';

type MatchedLook = Look & { lookup: UsernameProfile; pixels: Pixel[] };

function usePlayerLookup(name: string | null, editing: boolean): MatchedLook | null {
  const [found, setFound] = useState<MatchedLook | null>(null);
  const match = found && found.lookup.username.toLowerCase() === name?.toLowerCase() ? found : null;

  // Stop accepting suggestions once the player has submitted this name and skin.
  useLayoutEffect(() => {
    if (!editing || match) return undefined;
    setFound(null);
    if (!name) return undefined;
    let current = true;
    const settle = (result: MatchedLook | null): void => {
      if (current) setFound(result);
    };
    const timer = window.setTimeout(() => {
      void lookupMinecraftSkin(name)
        .then(async (profile) => {
          if (!current || profile.username.toLowerCase() !== name.toLowerCase()) return;
          const src = lookupSkinFileUrl(profile);
          const pixels = await readPortrait(src);
          settle({ id: OWN_LOOK, name: `${profile.username}’s skin`, src, pixels, lookup: profile });
        })
        .catch(() => settle(null));
    }, LOOKUP_DELAY_MS);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [name, editing, match]);

  return match;
}

export function useIdentity(editing: boolean, onAuthenticated: () => void) {
  const { state } = accountsSnapshot.value;
  const canSignIn = microsoftSignInAvailable();
  const [signInError, setSignInError] = useState<string | null>(null);
  const signIn = async (): Promise<void> => {
    if (accountsOp.value) return;
    setSignInError(null);
    if (await signInWithMicrosoftAccount()) onAuthenticated();
    else setSignInError(accountsNotice.value);
  };
  const [name, setName] = useState('');
  const [lookId, setLookId] = useState<string | null>(null);

  useEffect(() => {
    void refreshAccountsData();
  }, []);

  const nameError = validateUsername(name);
  const typing = name.length < USERNAME_MIN_LEN && USERNAME_PATTERN.test(name);
  const account = activeAccount();
  const online = account?.online_mode_ready === true;
  const view: IdentityView = accountsOp.value === 'sign-in' ? 'waiting' : online ? 'signed-in' : 'offline';
  const match = usePlayerLookup(!nameError ? name.trim() : null, editing && view === 'offline');
  const look = DEFAULT_SKINS.find((candidate) => candidate.id === lookId) ?? match ?? DEFAULT_SKINS[0];

  const lookChosen = lookId === look.id;
  let player: Pick<Look, 'name' | 'src'> = look;
  let choice: Choice | null = null;
  if (view === 'signed-in' && account) {
    player = {
      name: account.display_name,
      src: profileSkinTextureSrc(account) ?? DEFAULT_SKINS[0].src,
    };
    choice = { kind: 'microsoft' };
  } else if (view === 'offline' && !nameError) {
    player = { src: look.src, name: name.trim() };
    choice = { kind: 'offline', name: name.trim(), look, lookChosen };
  }

  return {
    view,
    player,
    choice,
    name,
    nameError: name && !typing ? nameError : null,
    setName: (value: string) => {
      setSignInError(null);
      setName(clampPlayerNameInput(value));
    },
    looks: DEFAULT_SKINS,
    match,
    look,
    setLook: (id: string) => setLookId(id),
    canSignIn,
    signInUnavailable: state === 'unavailable' ? 'Microsoft sign-in is unavailable right now.' : null,
    signInError,
    signIn,
  };
}

export type Identity = ReturnType<typeof useIdentity>;
