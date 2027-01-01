import { useEffect, useRef, useState } from 'preact/hooks';
import { Sound } from '../app/sound';
import { setWardrobeNotice } from './wardrobe-state';
import { pickNativeSkinFile } from '../platform/native';
import { normalizeSkinUpload, skinActionErrorMessage } from './api';
import { type StagedSkinUpload } from './types';
import { type SkinVariant } from '../generated/SkinVariant';

/**
 * A picked skin PNG and its file input. Releases the preview and ignores a late answer when the
 * file is replaced, cleared or unmounted.
 */
export function useStagedSkinPng({ onDetected }: { onDetected?: (variant: SkinVariant) => void } = {}) {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const urlRef = useRef<string | null>(null);
  const tokenRef = useRef(0);
  const [staged, setStaged] = useState<StagedSkinUpload | null>(null);

  const resetInput = (): void => {
    if (inputRef.current) inputRef.current.value = '';
  };

  const release = (): void => {
    tokenRef.current += 1;
    if (urlRef.current) {
      URL.revokeObjectURL(urlRef.current);
      urlRef.current = null;
    }
  };

  const clear = (): void => {
    release();
    setStaged(null);
    resetInput();
  };

  const refuse = (message: string): void => {
    setWardrobeNotice(message);
    resetInput();
  };

  const stage = (file: File): void => {
    Sound.ui('drop');
    const objectUrl = URL.createObjectURL(file);
    release();
    const token = tokenRef.current;
    urlRef.current = objectUrl;
    setWardrobeNotice(null);
    const checking: StagedSkinUpload = { file, objectUrl, detectedVariant: 'classic', normalizeStatus: 'checking' };
    setStaged(checking);

    void normalizeSkinUpload(file)
      .then((metadata) => {
        if (token !== tokenRef.current) return;
        onDetected?.(metadata.variant_suggestion);
        setStaged({
          ...checking,
          detectedVariant: metadata.variant_suggestion,
          normalizeStatus: 'ready',
          normalizedDataUrl: metadata.normalized_data_url,
        });
      })
      .catch((err) => {
        if (token !== tokenRef.current) return;
        setStaged({
          ...checking,
          normalizeStatus: 'error',
          normalizeError: skinActionErrorMessage(err, 'Skin validation failed.'),
        });
      });
  };

  /** Uses the system's file dialog, or the file input where there is none. */
  const openPicker = (admit: (file: File) => void): void => {
    resetInput();
    void (async () => {
      try {
        const nativeFile = await pickNativeSkinFile();
        if (nativeFile) {
          admit(nativeFile);
          return;
        }
        if (nativeFile === null) return;
        inputRef.current?.click();
      } catch (err) {
        setWardrobeNotice(skinActionErrorMessage(err, 'Could not open skin file.'));
      }
    })();
  };

  useEffect(() => release, []);

  return { inputRef, staged, stage, clear, refuse, resetInput, openPicker };
}
