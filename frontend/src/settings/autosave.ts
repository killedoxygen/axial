import { useEffect, useRef, useState } from 'preact/hooks';
import { setConfig } from './state';
import { getConfig, updateConfig } from './api';
import { flushLocalState } from '../app/local-state';
import { errMessage, toast } from '../app/toast';
import { nativeEditsSaved, onNativeEvent, saveEditsEventName } from '../platform/native';
import type { ConfigPatch } from '../generated/ConfigPatch';
import type { ConfigView } from '../generated/ConfigView';

let queue: Promise<unknown> = Promise.resolve();
/** Writes under way, each with whether it succeeds. */
const writes = new Set<Promise<boolean>>();
const drafts = new Set<() => void>();

/** Settings are written one after another, so the last edit wins. */
export function saveInOrder<T>(send: () => Promise<T>): Promise<T> {
  const sent = queue.then(send);
  const done = sent.then(
    () => true,
    () => false,
  );
  queue = done;
  writes.add(done);
  void done.then(() => writes.delete(done));
  return sent;
}

/** `flush` saves an edit that still waits for the user to stop typing or sliding. */
export function registerDraft(flush: () => void): () => void {
  drafts.add(flush);
  return () => {
    drafts.delete(flush);
  };
}

/** Saves every edit that still waits. False when a setting could not be saved. */
export async function flushEdits(): Promise<boolean> {
  for (const flush of drafts) flush();
  const [saved] = await Promise.all([Promise.all(writes), flushLocalState()]);
  return saved.every(Boolean);
}

export async function reloadApplication(): Promise<void> {
  // A backend that no longer answers must not keep the page from starting over.
  await Promise.race([flushEdits(), new Promise((resolve) => setTimeout(resolve, 1000))]);
  location.reload();
}

/** The desktop shell asks before it closes. */
export async function saveEditsOnClose(): Promise<void> {
  await onNativeEvent(saveEditsEventName, () => void flushEdits().finally(nativeEditsSaved));
}

export function saveConfigPatch(patch: ConfigPatch): Promise<ConfigView> {
  return saveInOrder(async () => {
    try {
      const saved = await updateConfig(patch);
      setConfig(saved);
      return saved;
    } catch (error) {
      // A lost reply does not say whether the change was saved.
      await getConfig().then(setConfig, () => undefined);
      throw error;
    }
  });
}

/** `send` saves a patch and shows what was stored. */
export function useAutoSave<Patch extends object>({
  send,
  errorLabel,
  flushPending,
}: {
  send: (patch: Patch) => Promise<unknown>;
  errorLabel: string;
  flushPending?: () => void;
}): {
  commit: (patch: Patch, opts?: { revert?: () => void; label?: string }) => void;
  saving: boolean;
} {
  const latest = useRef(new Map<string, symbol>());
  const mounted = useRef(true);
  const [pending, setPending] = useState(0);
  const draft = useRef(flushPending);
  draft.current = flushPending;

  useEffect(() => {
    mounted.current = true;
    const flush = (): void => draft.current?.();
    const remove = registerDraft(flush);
    return () => {
      mounted.current = false;
      remove();
      flush();
    };
  }, []);

  const commit = (patch: Patch, opts?: { revert?: () => void; label?: string }): void => {
    const edit = Symbol();
    const fields = Object.keys(patch);
    for (const field of fields) latest.current.set(field, edit);
    setPending((count) => count + 1);
    void (async () => {
      try {
        await send(patch);
        toast('Saved');
      } catch (error) {
        // A newer edit of the same field already shows something else.
        if (mounted.current && fields.every((field) => latest.current.get(field) === edit)) opts?.revert?.();
        toast(`Could not save ${opts?.label ?? errorLabel}: ${errMessage(error)}`, 'err');
      } finally {
        if (mounted.current) setPending((count) => count - 1);
      }
    })();
  };

  return { commit, saving: pending > 0 };
}
