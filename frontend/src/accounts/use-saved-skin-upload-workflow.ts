import { useState } from 'preact/hooks';
import {
  captureWardrobeContext,
  isWardrobeContextCurrent,
  runWardrobeOp,
  setWardrobeNotice,
  uploadSkinPng,
  wardrobeBusy,
  wardrobeOp,
} from './wardrobe-state';
import { isPngFile, skinActionErrorMessage, stagedSkinVariant, uploadSkinName } from './api';
import { useLift } from '../ui/use-lift';
import { usePngDrop } from './use-png-drop';
import { useStagedSkinPng } from './use-staged-skin-png';
import { NO_CAPE_VALUE, type UploadSkinVariant } from './types';
import { type SkinVariant } from '../generated/SkinVariant';

export function useSavedSkinUploadWorkflow() {
  const png = useStagedSkinPng();
  const stagedUpload = png.staged;
  const [skinName, setSkinName] = useState('');
  const [uploadVariant, setUploadVariant] = useState<UploadSkinVariant>('auto');
  const [stagedCapeId, setStagedCapeId] = useState<string>(NO_CAPE_VALUE);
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
    setStagedCapeId(NO_CAPE_VALUE);
  };

  const upload = async (file: File, applyAfterSave: boolean, variant: SkinVariant, capeId: string): Promise<void> => {
    const name = trimmedName || uploadSkinName(file);
    if (!name) {
      setWardrobeNotice('Name the skin before adding it.');
      return;
    }

    await runWardrobeOp({ kind: 'upload' }, async () => {
      const capture = captureWardrobeContext();
      setWardrobeNotice(null);
      try {
        await uploadSkinPng(file, {
          name,
          variant,
          capeId: capeId === NO_CAPE_VALUE ? undefined : capeId,
          applyAfterSave,
          capture,
        });
        if (!isWardrobeContextCurrent(capture)) return;
        setSkinName('');
        clearStagedUpload();
      } catch (err) {
        if (isWardrobeContextCurrent(capture)) setWardrobeNotice(skinActionErrorMessage(err, 'Could not save skin.'));
      } finally {
        png.resetInput();
      }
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
    setStagedCapeId(NO_CAPE_VALUE);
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
