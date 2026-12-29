import type { JSX } from 'preact';
import { deleteSavedSkin } from './wardrobe-state';
import { Button, Input, Notice, Status } from '../ui/Atoms';
import { Segmented } from '../ui/Segmented';
import { savedSkinFileUrl, stagedSkinPreviewSrc } from './api';
import { Field } from '../ui/Field';
import { SkinDialog } from './SkinDialog';
import { NO_CAPE_VALUE } from './types';
import { type MinecraftCape } from '../generated/MinecraftCape';
import { type SavedSkinRecord } from '../generated/SavedSkinRecord';
import { type SkinVariant } from '../generated/SkinVariant';
import type { useSavedSkinEditWorkflow } from './use-saved-skin-edit-workflow';

const ARM_MODELS: Array<{ value: SkinVariant; label: string }> = [
  { value: 'classic', label: 'Classic' },
  { value: 'slim', label: 'Slim' },
];

/** A saved skin's name, arm model, cape and texture. A PNG dropped on the dialog replaces the texture. */
export function SkinEditDialog({
  skin,
  edit,
  capes,
  capeSrc,
  deleting,
}: {
  skin: SavedSkinRecord | null;
  edit: ReturnType<typeof useSavedSkinEditWorkflow>;
  capes: MinecraftCape[];
  capeSrc: (capeId: string | null) => string | undefined;
  deleting: boolean;
}): JSX.Element | null {
  if (!skin) return null;
  const busy = edit.editBusyKey !== null;
  const locked = busy || edit.editDetectBusyKey !== null;
  const replacement = edit.editReplacement;
  return (
    <SkinDialog
      title="Edit skin"
      busy={busy}
      preview={{
        src: replacement ? stagedSkinPreviewSrc(replacement) : savedSkinFileUrl(skin),
        name: edit.trimmedEditName || skin.name,
        variant: edit.editVariant,
        capeSrc: capeSrc(edit.editCapeId === NO_CAPE_VALUE ? null : edit.editCapeId),
      }}
      capes={capes}
      capeId={edit.editCapeId}
      onCapeChange={edit.setEditCapeId}
      canSave={Boolean(
        !locked && edit.editReplacementReady && edit.savedSkinEditHasChanges(skin) && edit.trimmedEditName.length > 0,
      )}
      extraAction={
        !skin.applied_at && (
          <Button variant="ghost" icon="trash" disabled={busy || deleting} onClick={() => void deleteSavedSkin(skin)}>
            Delete
          </Button>
        )
      }
      onClose={edit.cancelEdit}
      onSave={(wear) => void edit.saveSkinMetadata(skin.texture_key, wear)}
      dropKey={skin.texture_key}
      data-drop={edit.editReplacementDragActive}
      onDragEnter={edit.editReplacementDrop.onDragEnter}
      onDragOver={edit.editReplacementDrop.onDragOver}
      onDragLeave={edit.editReplacementDrop.onDragLeave}
      onDrop={edit.editReplacementDrop.onDrop}
    >
      <Field name="Name">
        <Input
          value={edit.editName}
          onChange={(value) => edit.setEditName(value.slice(0, 64))}
          placeholder="Skin name"
          ariaLabel="Skin name"
        />
      </Field>
      <Field name="Arm model">
        <div class="cp-setting-controls">
          <Segmented<SkinVariant>
            options={ARM_MODELS}
            value={edit.editVariant}
            onChange={(value) => {
              edit.setEditVariant(value);
              edit.setEditDetectError(null);
            }}
          />
          <Button
            variant="ghost"
            busy={edit.editDetectBusyKey === skin.texture_key}
            disabled={locked}
            title="Detect the arm model from the texture"
            onClick={() => void edit.detectSavedSkinModel(skin)}
          >
            Detect
          </Button>
        </div>
      </Field>
      <Field name="Texture">
        <div class="cp-setting-controls">
          <Button
            variant="secondary"
            icon="image"
            disabled={locked}
            title="Replace this skin's PNG, or drop a file on this dialog"
            onClick={edit.openEditTexturePicker}
          >
            Replace PNG
          </Button>
          {replacement &&
            (replacement.normalizeStatus === 'checking' ? (
              <Status busy>Checking</Status>
            ) : (
              replacement.normalizeStatus === 'ready' && <Status tone="ok">Ready</Status>
            ))}
          {replacement && (
            <Button variant="ghost" disabled={busy} onClick={edit.clearEditReplacement}>
              Remove
            </Button>
          )}
        </div>
      </Field>
      {(edit.editDetectError || replacement?.normalizeStatus === 'error') && (
        <Notice tone="err" role="alert">
          <p>{edit.editDetectError || replacement?.normalizeError || 'Skin validation failed.'}</p>
        </Notice>
      )}
    </SkinDialog>
  );
}
