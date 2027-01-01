import { useEffect, useRef, useState } from 'preact/hooks';
import {
  captureWardrobeContext,
  endLookupPreview,
  isWardrobeContextCurrent,
  keepDoor,
  previewLookupSkin,
  runWardrobeOp,
  selectSavedSkin,
  setWardrobeNotice,
  wardrobeAction,
  wardrobeData,
  wardrobeOp,
  wearSavedSkin,
} from './wardrobe-state';
import { clampPlayerNameInput, validateUsername } from './player-name';
import { lookupMinecraftSkin, lookupSkinFileUrl, saveLookupSkin, skinActionErrorMessage } from './api';
import { fetchTextureBlob } from './skin-textures';
import type { UsernameProfile } from '../generated/UsernameProfile';

export function useSavedSkinLookupWorkflow() {
  const [lookupUsername, setLookupUsername] = useState('');
  const [lookupProfile, setLookupProfile] = useState<UsernameProfile | null>(null);
  const [lookupState, setLookupState] = useState<'idle' | 'loading' | 'ready' | 'error'>('idle');
  const [lookupError, setLookupError] = useState<string | null>(null);
  const lookupRequest = useRef(0);

  useEffect(
    () => () => {
      lookupRequest.current += 1;
    },
    [],
  );

  const lookupBusy = wardrobeOp.value?.kind === 'lookup';
  const trimmedLookupUsername = lookupUsername.trim();
  const lookupUsernameError = trimmedLookupUsername ? validateUsername(trimmedLookupUsername) : null;

  const lookupSkin = async (): Promise<void> => {
    if (!trimmedLookupUsername) {
      setLookupState('error');
      setLookupError('Enter a Minecraft username.');
      return;
    }
    if (lookupUsernameError) {
      setLookupState('error');
      setLookupError(lookupUsernameError);
      return;
    }

    await runWardrobeOp({ kind: 'lookup' }, async () => {
      const requestId = ++lookupRequest.current;
      const capture = captureWardrobeContext();
      setLookupState('loading');
      setLookupError(null);
      setLookupProfile(null);
      setWardrobeNotice(null);
      try {
        const profile = await lookupMinecraftSkin(trimmedLookupUsername);
        // The door opens with the figure behind it.
        const src = lookupSkinFileUrl(profile);
        await fetchTextureBlob(src, src).catch(() => {});
        if (requestId !== lookupRequest.current || !isWardrobeContextCurrent(capture)) return;
        setLookupProfile(profile);
        setLookupState('ready');
        previewLookupSkin();
      } catch (err) {
        if (requestId !== lookupRequest.current || !isWardrobeContextCurrent(capture)) return;
        setLookupState('error');
        setLookupError(skinActionErrorMessage(err, 'Could not find that player skin.'));
      }
    });
  };

  const resetLookupForm = (): void => {
    lookupRequest.current += 1;
    setLookupProfile(null);
    setLookupState('idle');
    setLookupError(null);
    setLookupUsername('');
  };

  const saveUsernameSkin = async (applyAfterSave: boolean): Promise<void> => {
    if (!lookupProfile) {
      setWardrobeNotice('Search for a Minecraft profile before saving this skin.');
      return;
    }

    await wardrobeAction({ kind: 'lookup' }, 'Could not save player skin.', async () => {
      const capture = captureWardrobeContext();
      const { username, variant } = lookupProfile;
      const { skins } = wardrobeData.value;
      const saved = await saveLookupSkin(username, variant);
      if (!isWardrobeContextCurrent(capture)) return;
      if (!skins.some((skin) => skin.texture_key === saved.texture_key)) keepDoor('lookup', saved.texture_key);
      resetLookupForm();
      endLookupPreview();
      selectSavedSkin(saved.texture_key);
      if (!applyAfterSave) return `${username}'s skin added to your library`;
      await wearSavedSkin(saved.texture_key, capture);
    });
  };

  const handleLookupUsernameChange = (value: string): void => {
    lookupRequest.current += 1;
    setLookupUsername(clampPlayerNameInput(value));
    setLookupProfile(null);
    setLookupState('idle');
    setLookupError(null);
    setWardrobeNotice(null);
    endLookupPreview();
  };

  return {
    lookupUsername,
    lookupProfile,
    lookupState,
    lookupError,
    lookupBusy,
    lookupSkin,
    saveUsernameSkin,
    handleLookupUsernameChange,
  };
}
