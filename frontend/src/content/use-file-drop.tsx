import type { JSX, RefObject } from 'preact';
import { useEffect, useRef, useState } from 'preact/hooks';
import { Sound } from '../app/sound';
import {
  nativeDragPositionHitsElement,
  onNativeContentDragDrop,
  pickNativeContentFiles,
  type NativeContentKind,
} from './native-files';
import { errMessage } from '../app/toast';
import { useLift } from '../ui/use-lift';
import type { ContentFile } from '../platform/transport';

const EXTENSION: Record<NativeContentKind, string> = { mod: '.jar', modpack: '.mrpack' };
const WRONG_FILES: Record<NativeContentKind, string> = {
  mod: 'Drop .jar mod files here.',
  modpack: 'Drop one .mrpack modpack file here.',
};

function contentFilesOfKind(files: File[], kind: NativeContentKind): File[] | string {
  const matching = files.filter((file) => file.name.toLowerCase().endsWith(EXTENSION[kind]));
  if (matching.length === 0 || matching.length !== files.length) return WRONG_FILES[kind];
  if (kind === 'modpack' && matching.length !== 1) return WRONG_FILES[kind];
  return matching;
}

/** Browser drops arrive as DOM events; desktop drops arrive from the native shell
 * for the surface under the pointer. */
export function useContentFileDrop({
  kind,
  surfaceRef,
  enabled,
  onFiles,
  onError,
}: {
  kind: NativeContentKind;
  surfaceRef: RefObject<HTMLElement | null>;
  enabled: boolean;
  onFiles: (files: ContentFile[]) => void;
  onError: (message: string) => void;
}): {
  active: boolean;
  handlers: {
    onDragEnter: (event: DragEvent) => void;
    onDragOver: (event: DragEvent) => void;
    onDragLeave: (event: DragEvent) => void;
    onDrop: (event: DragEvent) => void;
  };
} {
  const [active, setActive] = useState(false);
  useLift(active);
  const depth = useRef(0);
  const latest = useRef({ enabled, onFiles, onError });
  latest.current = { enabled, onFiles, onError };
  const take = (files: ContentFile[]): void => {
    Sound.ui('drop');
    latest.current.onFiles(files);
  };

  useEffect(() => {
    let alive = true;
    let subscription: { close(): void } | null = null;
    void onNativeContentDragDrop((payload) => {
      if (!alive) return;
      const over =
        payload.kind === kind &&
        latest.current.enabled &&
        nativeDragPositionHitsElement(payload.position, surfaceRef.current);
      if (payload.type === 'enter' || payload.type === 'over') {
        setActive(over);
        return;
      }
      setActive(false);
      if (payload.type !== 'drop' || !over) return;
      if (payload.error) {
        latest.current.onError(payload.error);
        return;
      }
      if (payload.selection) take(payload.selection.files);
    }).then((next) => {
      if (alive) subscription = next;
      else next?.close();
    });
    return () => {
      alive = false;
      subscription?.close();
    };
  }, [kind, surfaceRef]);

  const carriesFiles = (event: DragEvent): boolean => Array.from(event.dataTransfer?.types ?? []).includes('Files');
  return {
    active,
    handlers: {
      onDragEnter(event) {
        if (!carriesFiles(event) || !latest.current.enabled) return;
        event.preventDefault();
        depth.current += 1;
        setActive(true);
      },
      onDragOver(event) {
        if (!carriesFiles(event) || !latest.current.enabled) return;
        event.preventDefault();
        if (event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
      },
      onDragLeave(event) {
        if (!carriesFiles(event)) return;
        depth.current = Math.max(0, depth.current - 1);
        if (depth.current === 0) setActive(false);
      },
      onDrop(event) {
        if (!carriesFiles(event) || !latest.current.enabled) return;
        event.preventDefault();
        depth.current = 0;
        setActive(false);
        const files = contentFilesOfKind(Array.from(event.dataTransfer?.files ?? []), kind);
        if (typeof files === 'string') latest.current.onError(files);
        else take(files);
      },
    },
  };
}

/** The system's file dialog, or the file input where there is none. */
export function useContentFilePicker({
  kind,
  onFiles,
  onError,
}: {
  kind: NativeContentKind;
  onFiles: (files: ContentFile[]) => void;
  onError: (message: string) => void;
}): { pick: () => void; input: JSX.Element } {
  const inputRef = useRef<HTMLInputElement | null>(null);

  const pick = (): void => {
    void pickNativeContentFiles(kind)
      .then((files) => {
        if (files === undefined) inputRef.current?.click();
        else if (files) onFiles(files);
      })
      .catch((error: unknown) => onError(errMessage(error)));
  };

  const input = (
    <input
      ref={inputRef}
      type="file"
      accept={EXTENSION[kind]}
      multiple={kind === 'mod'}
      hidden
      onChange={(event) => {
        const chosen = Array.from(event.currentTarget.files ?? []);
        event.currentTarget.value = '';
        if (chosen.length === 0) return;
        const files = contentFilesOfKind(chosen, kind);
        if (typeof files === 'string') onError(files);
        else onFiles(files);
      }}
    />
  );

  return { pick, input };
}
