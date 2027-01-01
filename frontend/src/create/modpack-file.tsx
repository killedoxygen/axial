import type { JSX, RefObject } from 'preact';
import { useRef, useState } from 'preact/hooks';
import { identifyModpackFile } from './api';
import { useContentFileDrop, useContentFilePicker } from '../content/use-file-drop';
import type { ContentFile } from '../platform/transport';
import { beginCreateIntent, openCreateModpack } from '../app/route';
import { errMessage } from '../app/toast';

export function useModpackFileImport(
  surfaceRef: RefObject<HTMLElement | null>,
  enabled: boolean,
  onPack: typeof openCreateModpack = openCreateModpack,
): {
  busy: boolean;
  error: string | null;
  dropActive: boolean;
  dropHandlers: ReturnType<typeof useContentFileDrop>['handlers'];
  pick: () => void;
  input: JSX.Element;
} {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const busyRef = useRef(false);

  const open = (files: ContentFile[]): void => {
    const [file] = files;
    if (!file || busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    const isCurrent = beginCreateIntent();
    void identifyModpackFile(file)
      .then((target) => {
        if (isCurrent()) onPack(target);
      })
      .catch((reason: unknown) => {
        if (isCurrent()) setError(errMessage(reason));
      })
      .finally(() => {
        busyRef.current = false;
        setBusy(false);
      });
  };
  const drop = useContentFileDrop({
    kind: 'modpack',
    surfaceRef,
    enabled: enabled && !busy,
    onFiles: open,
    onError: setError,
  });

  const picker = useContentFilePicker({ kind: 'modpack', onFiles: open, onError: setError });
  const pick = (): void => {
    if (!busyRef.current) picker.pick();
  };

  return { busy, error, dropActive: drop.active, dropHandlers: drop.handlers, pick, input: picker.input };
}
