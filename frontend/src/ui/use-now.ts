import { useEffect, useState } from 'preact/hooks';

const idleListeners = new Set<(idle: boolean) => void>();
let idle = false;

/** Mounted once by the shell while a game owns the foreground. */
export function restDuringGameplay(): () => void {
  const change = (next: boolean): void => {
    if (next === idle) return;
    idle = next;
    document.documentElement.toggleAttribute('data-game-idle', idle);
    for (const listener of idleListeners) listener(idle);
  };
  const sync = (): void => change(document.hidden || !document.hasFocus());
  window.addEventListener('blur', sync);
  window.addEventListener('focus', sync);
  document.addEventListener('visibilitychange', sync);
  sync();
  return () => {
    window.removeEventListener('blur', sync);
    window.removeEventListener('focus', sync);
    document.removeEventListener('visibilitychange', sync);
    change(false);
  };
}

export function onGameplayIdle(listener: (idle: boolean) => void): () => void {
  idleListeners.add(listener);
  if (idle) listener(true);
  return () => {
    idleListeners.delete(listener);
  };
}

export function presentationPaused(): boolean {
  return idle || document.hidden;
}

/** Only presentation work may sleep. Session lifecycles and recovery continue. */
export function whileVisible(refresh: () => void, intervalMs: number): () => void {
  let timer: number | undefined;
  const sync = (): void => {
    if (presentationPaused()) {
      window.clearInterval(timer);
      timer = undefined;
      return;
    }
    if (timer !== undefined) return;
    refresh();
    timer = window.setInterval(refresh, intervalMs);
  };
  document.addEventListener('visibilitychange', sync);
  const unsubscribe = onGameplayIdle(sync);
  sync();
  return () => {
    unsubscribe();
    document.removeEventListener('visibilitychange', sync);
    window.clearInterval(timer);
  };
}

export function useNowTicker(active: boolean, intervalMs = 1000): number {
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!active) return;
    return whileVisible(() => setNow(Date.now()), intervalMs);
  }, [active, intervalMs]);

  return now;
}
