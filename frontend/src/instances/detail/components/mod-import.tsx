import type { JSX, RefObject } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { useContentFileDrop, useContentFilePicker } from '../../../content/use-file-drop';
import type { ContentFile } from '../../../platform/transport';
import { toast } from '../../../app/toast';
import { importModFiles } from '../mod-import';

export function useModImport(
  instanceId: string,
  surfaceRef: RefObject<HTMLElement | null>,
  onImported: () => void,
): {
  busy: boolean;
  dropActive: boolean;
  dropHandlers: ReturnType<typeof useContentFileDrop>['handlers'];
  pick: () => void;
  input: JSX.Element;
} {
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);

  const add = (files: ContentFile[]): void => {
    if (busyRef.current) {
      toast('Wait for the current mod files to finish adding.', 'warn');
      return;
    }
    busyRef.current = true;
    setBusy(true);
    void importModFiles(instanceId, files)
      .then((added) => {
        if (added) onImported();
      })
      .finally(() => {
        busyRef.current = false;
        setBusy(false);
      });
  };
  const fail = (message: string): void => void toast(message, 'err');
  const drop = useContentFileDrop({ kind: 'mod', surfaceRef, enabled: !busy, onFiles: add, onError: fail });

  const picker = useContentFilePicker({ kind: 'mod', onFiles: add, onError: fail });
  const pick = (): void => {
    if (!busyRef.current) picker.pick();
  };

  return { busy, dropActive: drop.active, dropHandlers: drop.handlers, pick, input: picker.input };
}
