import type { JSX } from 'preact';
import { memo } from 'preact/compat';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Button, IconButton } from './Atoms';
import { Face } from './Face';
import { Sound } from '../app/sound';
import { toasts, dismissToast, type ToastItem } from '../app/toast';
import { showOnboardingOverlay } from '../app/route';
import { useLeave } from './use-leave';
import { leaveBehind, settleChildren } from './motion';

const edges = ['top', 'bottom', 'left'] as const;
const Mascot = memo(Face);

const OFF_THE_EDGE = 20;

/**
 * Notices lie over the page's end, so the page ends that much later and whatever is under them scrolls clear. The
 * room comes and goes below what is in view, never moving it: one that is still scrolled into waits.
 */
function useRoomBelowPage(host: { current: HTMLElement | null }): void {
  useLayoutEffect(() => {
    const list = host.current;
    if (!list || typeof ResizeObserver === 'undefined') return undefined;
    const root = document.documentElement.style;
    let room = 0;
    const fit = (): void => {
      const covered = list.offsetHeight && list.offsetHeight + OFF_THE_EDGE;
      if (covered === room) return;
      const view = document.querySelector('.cp-view');
      const below = view ? view.scrollHeight - view.clientHeight - view.scrollTop : room;
      room = Math.max(covered, Math.min(room, Math.ceil(room - below)));
      root.setProperty('--notices', `${room}px`);
    };
    const observer = new ResizeObserver(fit);
    observer.observe(list);
    document.addEventListener('scroll', fit, { capture: true, passive: true });
    return () => {
      observer.disconnect();
      document.removeEventListener('scroll', fit, { capture: true });
      root.removeProperty('--notices');
    };
  }, []);
}

export function ToastHost(): JSX.Element {
  const host = useRef<HTMLDivElement | null>(null);
  useRoomBelowPage(host);
  const { current: owners } = useRef<number[]>([]);
  // The welcome pages answer for themselves. Over them only a warning shows, such as lost records.
  const wanted = showOnboardingOverlay.value ? toasts.value.filter(({ tone }) => tone === 'warn') : toasts.value;
  // Those that stay until they are closed make room for the others.
  const stays = (item: ToastItem): number => Number(item.duration === Infinity);
  const visible = [...wanted].sort((a, b) => stays(a) - stays(b)).slice(0, edges.length);
  // Only new arrivals claim a free edge. A card keeps its pose as the stack moves.
  for (const { id } of visible) {
    if (owners.includes(id)) continue;
    const free = edges.findIndex((_, i) => !visible.some((item) => item.id === owners[i]));
    owners[free] = id;
  }
  return (
    <div
      class="cp-toasts"
      role="log"
      aria-label="Notifications"
      aria-relevant="additions"
      data-modal-reachable
      data-settles
      ref={(list) => {
        host.current = list;
        return settleChildren(list);
      }}
    >
      {visible.map((item) => (
        <Toast key={item.id} item={item} edge={edges[owners.indexOf(item.id)]} />
      ))}
    </div>
  );
}

function Toast({ item, edge }: { item: ToastItem; edge: (typeof edges)[number] }): JSX.Element {
  const { id, tone, message, detail, actions } = item;
  const leaving = useLeave<HTMLDivElement>((card) => {
    // Start the retreat from the current pose, even midway through the peek.
    if (card?.getClientRects().length) {
      for (const motion of card.getAnimations({ subtree: true })) motion.commitStyles();
    }
    leaveBehind(card);
  });
  const cameFrom = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => Sound.ui(tone === 'err' ? 'wrong' : 'message'), []);
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const held = hover || focus;

  // Time only counts while the message is visible and the user isn't interacting with it.
  const remaining = useRef(0);
  useLayoutEffect(() => {
    const brief = item.tone === 'err' || item.tone === 'warn' ? 7000 : 4000;
    remaining.current = item.duration ?? (item.actions || item.detail ? 10000 : brief);
  }, [item]);
  useLayoutEffect(() => {
    if (held || remaining.current === Infinity) return;
    const start = performance.now();
    const timer = setTimeout(() => dismissToast(item.id), remaining.current);
    return () => {
      clearTimeout(timer);
      remaining.current = Math.max(1500, remaining.current - (performance.now() - start));
    };
  }, [item, held]);

  const close = (control: EventTarget | null): void => {
    if (control instanceof Element && control.contains(document.activeElement))
      cameFrom.current?.focus({ preventScroll: true });
    dismissToast(id);
  };
  return (
    <div
      ref={leaving}
      class="cp-toast cp-pop"
      data-tone={tone}
      data-edge={edge}
      data-stays={item.duration === Infinity}
      role="group"
      aria-label={{ ok: 'Success', info: 'Information', warn: 'Warning', err: 'Error', mute: 'Waiting' }[tone]}
      onMouseEnter={() => setHover(true)}
      onMouseLeave={() => setHover(false)}
      onFocusIn={(e) => {
        const from = e.relatedTarget;
        if (from instanceof HTMLElement && !e.currentTarget.contains(from)) cameFrom.current = from;
        setFocus(true);
      }}
      onFocusOut={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocus(false);
      }}
      onKeyDown={(e) => {
        if (e.key !== 'Escape') return;
        e.preventDefault();
        e.stopPropagation();
        close(e.currentTarget);
      }}
    >
      <span class="cp-toast-art" aria-hidden="true">
        <span class="cp-toast-head">
          <Mascot tone={tone} size={38} />
        </span>
        <span class="cp-toast-paw" />
        <span class="cp-toast-paw" />
      </span>
      <div class="cp-notice-copy">
        <strong>{message}</strong>
        {detail && <p>{detail}</p>}
      </div>
      {actions && (
        <div class="cp-toast-actions">
          {actions.map((action) => (
            <Button
              key={action.label}
              variant={action.primary ? 'primary' : 'ghost'}
              title={action.title}
              onClick={(e) => {
                close(e.currentTarget);
                action.run();
              }}
            >
              {action.label}
            </Button>
          ))}
        </div>
      )}
      <IconButton icon="x" tooltip="Dismiss" onClick={(e) => close(e.currentTarget)} />
    </div>
  );
}
