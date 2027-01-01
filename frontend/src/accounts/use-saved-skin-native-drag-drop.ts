import type { RefObject } from 'preact';
import { useEffect, useRef } from 'preact/hooks';
import { onNativeDragDrop, type NativeDragDropPayload } from '../platform/native';
import { nativeDragPositionHitsElement, nativeDragTargetElement } from '../content/native-files';

export function useSavedSkinNativeDragDrop({
  dropSurfaceRef,
  editKey,
  setUploadDragActive,
  setEditReplacementDragActive,
  notifyError,
  stageUploadFile,
  stageEditReplacementFile,
}: {
  dropSurfaceRef: RefObject<HTMLElement | null>;
  editKey: string | null;
  setUploadDragActive: (active: boolean) => void;
  setEditReplacementDragActive: (active: boolean) => void;
  notifyError: (text: string) => void;
  stageUploadFile: (file: File) => void;
  stageEditReplacementFile: (file: File) => void;
}): void {
  const latest = useRef({ editKey, stageUploadFile, stageEditReplacementFile });
  useEffect(() => {
    latest.current = { editKey, stageUploadFile, stageEditReplacementFile };
  });

  useEffect(() => {
    let active = true;
    let subscription: { close(): void } | null = null;

    const editDropTextureKeyForPayload = (payload: NativeDragDropPayload): string | null => {
      const target = nativeDragTargetElement<HTMLElement>(payload.position, '[data-saved-skin-edit-drop-surface]');
      const textureKey = target?.getAttribute('data-saved-skin-edit-drop-surface') ?? null;
      return textureKey && textureKey === latest.current.editKey ? textureKey : null;
    };

    const handleNativeDragDrop = (payload: NativeDragDropPayload): void => {
      if (!active) return;
      if (payload.type === 'leave') {
        setUploadDragActive(false);
        setEditReplacementDragActive(false);
        return;
      }

      const editDropTextureKey = editDropTextureKeyForPayload(payload);
      const overDropSurface = nativeDragPositionHitsElement(payload.position, dropSurfaceRef.current);
      const overEditDropSurface = Boolean(editDropTextureKey);

      if (payload.type === 'enter' || payload.type === 'over') {
        setEditReplacementDragActive(payload.eligible && overEditDropSurface);
        setUploadDragActive(payload.eligible && !overEditDropSurface && overDropSurface);
        return;
      }

      setUploadDragActive(false);
      setEditReplacementDragActive(false);
      if (payload.type !== 'drop' || (!overDropSurface && !overEditDropSurface)) return;
      if (payload.error) {
        notifyError(payload.error);
        return;
      }
      if (!payload.file) return;
      if (overEditDropSurface) {
        latest.current.stageEditReplacementFile(payload.file);
      } else {
        latest.current.stageUploadFile(payload.file);
      }
    };

    void onNativeDragDrop(handleNativeDragDrop).then((nextSubscription) => {
      if (!active) {
        nextSubscription?.close();
        return;
      }
      subscription = nextSubscription;
    });

    return () => {
      active = false;
      setUploadDragActive(false);
      setEditReplacementDragActive(false);
      subscription?.close();
    };
  }, [dropSurfaceRef, setEditReplacementDragActive, notifyError, setUploadDragActive]);
}
