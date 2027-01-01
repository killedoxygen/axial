import type { ComponentChildren, HTMLAttributes, JSX } from 'preact';
import { createPortal } from 'preact';
import { useEffect, useLayoutEffect, useRef } from 'preact/hooks';
import { Sound } from '../app/sound';
import { leaveBehind } from './motion';
import { cn } from './cn';
import { dialogOpen } from './Dialog';
import { DialogCard, type DialogProps } from './DialogCard';

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** Holds the focus. Escape or a press beside it closes it. */
export function Modal({
  label,
  onClose: close,
  class: extra,
  children,
  ...props
}: {
  label: string;
  onClose: () => void;
  class?: string;
  children: ComponentChildren;
} & Pick<HTMLAttributes<HTMLDivElement>, 'onKeyDown'>): JSX.Element {
  const panelRef = useRef<HTMLDivElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);
  const suspended = dialogOpen.value;

  useLayoutEffect(() => {
    Sound.ui('rise');
    return () => {
      Sound.ui('fall');
      // An effect would clean up too late to still find them.
      leaveBehind(overlayRef.current);
      leaveBehind(panelRef.current);
    };
  }, []);

  useEffect(() => {
    const previouslyFocused = document.activeElement as HTMLElement | null;
    const panel = panelRef.current;
    const autofocus =
      panel?.querySelector<HTMLElement>('[data-autofocus]') ?? panel?.querySelector<HTMLElement>('input, button');
    if (!dialogOpen.value) (autofocus ?? panel)?.focus();

    const onKeyDown = (e: KeyboardEvent): void => {
      if (e.defaultPrevented || dialogOpen.value) return;
      if (e.key === 'Escape') {
        e.stopPropagation();
        close();
        return;
      }
      if (e.key === 'Tab' && panel) {
        // Toasts with an action can be reached from the dialog, in the same Tab cycle.
        const groups = [panel, ...document.querySelectorAll<HTMLElement>('[data-modal-reachable]')]
          .map((scope) => ({
            scope,
            items: Array.from(scope.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
              (el) => !el.closest('[data-leaving]') && (el.offsetParent !== null || el === document.activeElement),
            ),
          }))
          .filter((group) => group.items.length > 0);
        if (groups.length === 0) return;
        const active = document.activeElement;
        const at = groups.findIndex((group) => group.scope.contains(active));
        const step = (to: number): void => {
          e.preventDefault();
          const { items } = groups[(to + groups.length) % groups.length]!;
          (e.shiftKey ? items[items.length - 1]! : items[0]!).focus();
        };
        if (at === -1) step(e.shiftKey ? -1 : 0);
        else if (e.shiftKey && (active === panel || active === groups[at]!.items[0])) step(at - 1);
        else if (!e.shiftKey && active === groups[at]!.items[groups[at]!.items.length - 1]) step(at + 1);
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('keydown', onKeyDown);
      if (!dialogOpen.value) previouslyFocused?.focus?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return createPortal(
    <>
      <div
        data-slot="modal-overlay"
        ref={overlayRef}
        class="cp-veil"
        data-window-drag-strip
        onClick={suspended ? undefined : close}
        inert={suspended}
        aria-hidden="true"
      />
      <div
        data-slot="modal-content"
        role="dialog"
        tabIndex={-1}
        ref={panelRef}
        class={cn('cp-modal', extra)}
        aria-label={label}
        {...props}
        aria-modal={suspended ? undefined : 'true'}
        aria-hidden={suspended ? 'true' : undefined}
        inert={suspended}
      >
        {children}
      </div>
    </>,
    document.body,
  );
}

export function Dialog(props: DialogProps & { onClose: () => void }): JSX.Element {
  return (
    <Modal label={props.title} onClose={() => !props.busy && props.onClose()}>
      <DialogCard {...props} />
    </Modal>
  );
}
