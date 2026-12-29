import type { ComponentChildren, JSX } from 'preact';
import { Button } from '../ui/Atoms';
import { Field } from '../ui/Field';
import { Dialog } from '../ui/Modal';
import { CapePicker } from './CapePicker';
import { LazySkinThreePreview } from './LazySkinThreePreview';
import { wardrobeContext } from './wardrobe-state';
import type { MinecraftCape } from '../generated/MinecraftCape';
import type { SkinVariant } from '../generated/SkinVariant';

/**
 * Adding or editing a skin: the figure in a holder at the left, its fields beside it, and the same ways out: cancel,
 * save, and with a Microsoft account save and wear.
 */
export function SkinDialog({
  title,
  busy,
  preview,
  capes,
  capeId,
  onCapeChange,
  canSave,
  extraAction,
  dropKey,
  onClose,
  onSave,
  children,
  ...surface
}: {
  title: string;
  busy: boolean;
  preview: { src: string; name: string; variant: SkinVariant; capeSrc?: string };
  capes: MinecraftCape[];
  capeId: string;
  onCapeChange: (value: string) => void;
  canSave: boolean;
  extraAction?: ComponentChildren;
  /** The saved skin a PNG dropped on this dialog replaces; the native drop finds the dialog by it. */
  dropKey?: string;
  onClose: () => void;
  onSave: (wear: boolean) => void;
  children: ComponentChildren;
} & Pick<JSX.HTMLAttributes<HTMLDivElement>, 'onDragEnter' | 'onDragOver' | 'onDragLeave' | 'onDrop'> & {
    'data-drop'?: boolean;
  }): JSX.Element {
  const { skinActionsEnabled: canWear, account } = wardrobeContext.value;
  return (
    <Dialog
      wide
      title={title}
      data-saved-skin-edit-drop-surface={dropKey}
      {...surface}
      busy={busy}
      onClose={onClose}
      quiet={extraAction}
      actions={
        <>
          <Button
            variant={account ? 'secondary' : 'primary'}
            busy={!account && busy}
            disabled={!canSave}
            onClick={() => onSave(false)}
          >
            Save
          </Button>
          {account && (
            <Button
              icon="check"
              busy={busy}
              disabled={!canSave || !canWear}
              title={canWear ? 'Save, then wear on the active Minecraft account' : account.skin_action.disabled_reason}
              sound="affirm"
              onClick={() => onSave(true)}
            >
              Save and wear
            </Button>
          )}
        </>
      }
    >
      <div class="cp-skin-dialog">
        <LazySkinThreePreview {...preview} />
        <div class="cp-settings">
          {children}
          {capes.length > 0 && (
            <Field name="Cape">
              <CapePicker capes={capes} value={capeId} onChange={onCapeChange} />
            </Field>
          )}
        </div>
      </div>
    </Dialog>
  );
}
