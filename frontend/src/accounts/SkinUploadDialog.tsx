import type { JSX } from 'preact';
import { setWardrobeNotice } from './wardrobe-state';
import { Input, Notice, Status } from '../ui/Atoms';
import { Segmented } from '../ui/Segmented';
import { stagedSkinPreviewSrc } from './api';
import { Field } from '../ui/Field';
import { SkinDialog } from './SkinDialog';
import { NO_CAPE_VALUE, type UploadSkinVariant } from './types';
import { type MinecraftCape } from '../generated/MinecraftCape';
import type { useSavedSkinUploadWorkflow } from './use-saved-skin-upload-workflow';

const ARM_MODELS: Array<{ value: UploadSkinVariant; label: string }> = [
  { value: 'auto', label: 'Auto' },
  { value: 'classic', label: 'Classic' },
  { value: 'slim', label: 'Slim' },
];

/** A PNG that was picked or dropped, before it is saved: its name, arm model and cape. */
export function SkinUploadDialog({
  upload,
  capes,
  capeSrc,
}: {
  upload: ReturnType<typeof useSavedSkinUploadWorkflow>;
  capes: MinecraftCape[];
  capeSrc: (capeId: string | null) => string | undefined;
}): JSX.Element | null {
  const staged = upload.stagedUpload;
  if (!staged || !upload.stagedVariant) return null;
  return (
    <SkinDialog
      title="Add skin"
      busy={upload.busy}
      preview={{
        src: stagedSkinPreviewSrc(staged),
        name: upload.stagedName,
        variant: upload.stagedVariant,
        capeSrc: capeSrc(upload.stagedCapeId === NO_CAPE_VALUE ? null : upload.stagedCapeId),
      }}
      capes={capes}
      capeId={upload.stagedCapeId}
      onCapeChange={upload.setStagedCapeId}
      canSave={upload.stagedCanSave}
      onClose={upload.clearStagedUpload}
      onSave={upload.saveStagedUpload}
    >
      <Field name="Name">
        <Input
          value={upload.skinName}
          onChange={(value) => {
            upload.setSkinName(value.slice(0, 64));
            setWardrobeNotice(null);
          }}
          placeholder={upload.stagedName || 'Skin name'}
          ariaLabel="Skin name"
        />
      </Field>
      <Field name="Arm model">
        <Segmented<UploadSkinVariant>
          options={ARM_MODELS}
          value={upload.uploadVariant}
          onChange={(value) => {
            upload.setUploadVariant(value);
            setWardrobeNotice(null);
          }}
        />
      </Field>
      {staged.normalizeStatus === 'error' ? (
        <Notice tone="err" role="alert">
          <p>{staged.normalizeError || 'This file is not a valid Minecraft skin.'}</p>
        </Notice>
      ) : (
        staged.normalizeStatus === 'checking' && <Status busy>Checking skin file</Status>
      )}
    </SkinDialog>
  );
}
