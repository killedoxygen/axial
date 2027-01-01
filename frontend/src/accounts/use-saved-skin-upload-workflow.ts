import { useState } from 'preact/hooks';
import {
  captureWardrobeContext,
  isWardrobeContextCurrent,
  setWardrobeNotice,
  uploadSkinPng,
  wardrobeAction,
  wardrobeBusy,
  wardrobeOp,
} from './wardrobe-state';
import { isPngFile, stagedSkinVariant, uploadSkinName } from './api';
import { useLift } from '../ui/use-lift';
import { usePngDrop } from './use-png-drop';
import { useStagedSkinPng } from './use-staged-skin-png';
import { type UploadSkinVariant } from './types';
import { type SkinVariant } from '../generated/SkinVariant';

export function useSavedSkinUploadWorkflow() {
  const png = useStagedSkinPng();
  const stagedUpload = png.staged;
  const [skinName, setSkinName] = useState('');
  const [uploadVariant, setUploadVariant] = useState<UploadSkinVariant>('auto');
  const [stagedCapeId, setStagedCapeId] = useState<string | null>(null);
  const [uploadDragActive, setUploadDragActive] = useState(false);
  useLift(uploadDragActive);

  const busy = wardrobeOp.value?.kind === 'upload';
  const trimmedName = skinName.trim();
  const canUpload = !wardrobeBusy();
  const stagedVariant = stagedUpload ? stagedSkinVariant(stagedUpload, uploadVariant) : null;
  const stagedName = stagedUpload ? trimmedName || uploadSkinName(stagedUpload.file) || 'Your skin' : '';
  const stagedCanSave = canUpload && stagedUpload?.normalizeStatus === 'ready';

  const clearStagedUpload = (): void => {
    png.clear();
    setSkinName('');
    setUploadVariant('auto');
    setStagedCapeId(null);
  };

  const upload = async (
    file: File,
    applyAfterSave: boolean,
    variant: SkinVariant,
    capeId: string | null,
  ): Promise<void> => {
    const name = trimmedName || uploadSkinName(file);
    if (!name) {
      setWardrobeNotice('Name the skin before adding it.');
      return;
    }

    await wardrobeAction({ kind: 'upload' }, 'Could not save skin.', async () => {
      const capture = captureWardrobeContext();
      await uploadSkinPng(file, {
        name,
        variant,
        capeId,
        applyAfterSave,
        capture,
      });
      if (isWardrobeContextCurrent(capture)) clearStagedUpload();
    });
  };

  const stageUploadFile = (file: File): void => {
    if (!isPngFile(file)) {
      png.refuse('A skin is a PNG file.');
      return;
    }
    if (wardrobeBusy()) {
      png.refuse('Wait for the current skin action to finish.');
      return;
    }
    setStagedCapeId(null);
    png.stage(file);
  };

  const uploadDrop = usePngDrop({
    busy: wardrobeBusy(),
    setActive: setUploadDragActive,
    notifyError: setWardrobeNotice,
    tooMany: 'Drop one PNG skin file.',
    stage: stageUploadFile,
  });

  const saveStagedUpload = (applyAfterSave: boolean): void => {
    if (!stagedUpload || !stagedVariant || !stagedCanSave) return;
    void upload(stagedUpload.file, applyAfterSave, stagedVariant, stagedCapeId);
  };

  const openUploadPicker = (): void => {
    png.openPicker(stageUploadFile);
  };

  return {
    fileInputRef: png.inputRef,
    stagedUpload,
    stagedVariant,
    stagedName,
    stagedCapeId,
    skinName,
    uploadVariant,
    uploadDragActive,
    busy,
    canUpload,
    stagedCanSave,
    uploadDrop,
    setSkinName,
    setUploadVariant,
    setStagedCapeId,
    setUploadDragActive,
    clearStagedUpload,
    stageUploadFile,
    openUploadPicker,
    saveStagedUpload,
  };
}
