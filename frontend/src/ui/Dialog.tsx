import type { JSX } from 'preact';
import { computed, signal } from '@preact/signals';
import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Sound } from '../app/sound';
import { useLeave } from './use-leave';
import { Button, Input, Status, type BtnVariant } from './Atoms';
import { DialogCard } from './DialogCard';
import { Field } from './Field';

type DialogResult = boolean | string | null;

interface DialogChoice<T extends string = string> {
  value: T;
  label: string;
  variant?: BtnVariant;
}

interface PromptOptions {
  title: string;
  placeholder?: string;
  confirmText?: string;
  destructive?: boolean;
  validate?: (value: string) => string | null;
  normalizeInput?: (value: string) => string;
  normalizeValue?: (value: string) => string;
}

interface DialogSpec extends Partial<PromptOptions> {
  kind: 'confirm' | 'prompt' | 'choice';
  title: string;
  message: string;
  initialValue?: string;
  choices?: DialogChoice[];
  returnFocus: HTMLElement | null;
  resolve: (v: DialogResult) => void;
}

const current = signal<DialogSpec | null>(null);
export const dialogOpen = computed(() => current.value !== null);
let pendingFocusReturn: { cancel: () => void; target: HTMLElement | null } | undefined;

function captureReturnFocus(): HTMLElement | null {
  const pending = pendingFocusReturn;
  pending?.cancel();
  const spec = current.value;
  if (spec) return spec.returnFocus;
  if (pending) return pending.target;
  return document.activeElement instanceof HTMLElement ? document.activeElement : null;
}

function finishDialog(spec: DialogSpec, result: DialogResult): void {
  if (current.value !== spec) return;
  current.value = null;
  spec.resolve(result);
  const focused = document.activeElement;
  const onFocus = (event: FocusEvent): void => {
    if (event.target !== focused && event.target !== document.body) cancel();
  };
  const frame = window.requestAnimationFrame(() => {
    cancel();
    const target = spec.returnFocus;
    if (
      !current.value &&
      target?.isConnected &&
      !target.closest('[inert]') &&
      (document.activeElement === focused || document.activeElement === document.body)
    ) {
      const focusTarget = target.matches(':disabled')
        ? target.closest<HTMLElement>('[data-slot="modal-content"]')
        : target;
      if (focusTarget?.isConnected && !focusTarget.closest('[inert]')) focusTarget.focus();
    }
  });
  const cancel = (): void => {
    window.cancelAnimationFrame(frame);
    document.removeEventListener('focusin', onFocus);
    if (pendingFocusReturn?.cancel === cancel) pendingFocusReturn = undefined;
  };
  pendingFocusReturn = { cancel, target: spec.returnFocus };
  document.addEventListener('focusin', onFocus);
}

/** Takes the place of a dialog that is still open, which counts as cancelled. */
function open<T>(spec: Omit<DialogSpec, 'returnFocus' | 'resolve'>, read: (result: DialogResult) => T): Promise<T> {
  return new Promise((resolve) => {
    const returnFocus = captureReturnFocus();
    current.value?.resolve(null);
    current.value = { ...spec, returnFocus, resolve: (result) => resolve(read(result)) };
  });
}

export function showConfirm(
  message: string,
  opts: { title: string; confirmText?: string; destructive?: boolean },
): Promise<boolean> {
  return open(
    { kind: 'confirm', message, ...opts, confirmText: opts.confirmText || 'Confirm' },
    (result) => result === true,
  );
}

export function showChoice<T extends string>(
  message: string,
  choices: Array<DialogChoice<T>>,
  opts: { title: string },
): Promise<T | null> {
  return open({ kind: 'choice', message, choices, ...opts }, (result) =>
    typeof result === 'string' ? (result as T) : null,
  );
}

export function prompt(message: string, initial: string, opts: PromptOptions): Promise<string | null> {
  return open(
    { kind: 'prompt', message, initialValue: initial, ...opts, confirmText: opts.confirmText || 'Confirm' },
    (result) => (typeof result === 'string' ? result : null),
  );
}

export function DialogHost(): JSX.Element | null {
  const spec = current.value;
  const [draft, setDraft] = useState('');
  const [touched, setTouched] = useState(false);
  const dialogRef = useRef<HTMLDivElement>(null);
  const leaving = useLeave<HTMLDivElement>();
  const inputRef = useRef<HTMLInputElement>(null);
  const primaryRef = useRef<HTMLButtonElement>(null);
  const choicePrimaryRef = useRef<HTMLButtonElement>(null);

  const promptError = spec?.kind === 'prompt' ? (spec.validate?.(draft) ?? null) : null;
  const showPromptError = spec?.kind === 'prompt' && promptError !== null && (touched || draft.length > 0);

  const resolveAs = (ok: boolean): void => {
    if (!spec) return;
    if (!ok || spec.kind !== 'prompt') {
      finishDialog(spec, ok);
      return;
    }
    if (promptError) {
      setTouched(true);
      return;
    }
    finishDialog(spec, spec.normalizeValue ? spec.normalizeValue(draft) : draft.trim());
  };

  useEffect(() => {
    if (showPromptError) Sound.ui('wrong');
  }, [showPromptError]);

  useLayoutEffect(() => {
    if (!spec) return;
    Sound.ui('rise');
    if (spec.kind === 'prompt') {
      setDraft(spec.initialValue || '');
      setTouched(false);
    }
    const focusFrame = window.requestAnimationFrame(() => {
      if (current.value !== spec) return;
      if (spec.kind === 'prompt') inputRef.current?.focus();
      else if (spec.kind === 'choice') {
        (choicePrimaryRef.current || dialogRef.current?.querySelector<HTMLButtonElement>('button'))?.focus();
      } else primaryRef.current?.focus();
    });
    const dialog = dialogRef.current;
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        resolveAs(false);
        return;
      }
      if (e.key !== 'Tab' || !dialog) return;
      const focusable = Array.from(
        dialog.querySelectorAll<HTMLElement>(
          'button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((el) => el.offsetParent !== null || el === document.activeElement);
      if (focusable.length === 0) {
        e.preventDefault();
        return;
      }
      const first = focusable[0]!;
      const last = focusable[focusable.length - 1]!;
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    };
    dialog?.addEventListener('keydown', onKey);
    return () => {
      Sound.ui('fall');
      dialog?.removeEventListener('keydown', onKey);
      window.cancelAnimationFrame(focusFrame);
    };
  }, [spec]);

  if (!spec) return null;

  return (
    <div
      ref={leaving}
      class="cp-veil cp-ask"
      data-window-drag-strip
      onClick={(e) => {
        if (e.target === e.currentTarget) resolveAs(false);
      }}
    >
      <DialogCard
        cardRef={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby="cp-dialog-title"
        titleId="cp-dialog-title"
        title={spec.title}
        face={spec.destructive ? 'warn' : undefined}
        lead={spec.kind !== 'prompt' && spec.message}
        wide={spec.kind === 'choice'}
        quiet={showPromptError && <Status tone="err">{promptError}</Status>}
        cancel="Cancel"
        onClose={() => resolveAs(false)}
        actions={
          spec.kind === 'choice' ? (
            spec.choices?.map((choice) => (
              <Button
                key={choice.value}
                buttonRef={choice.variant === 'primary' ? choicePrimaryRef : undefined}
                variant={choice.variant || 'secondary'}
                onClick={() => finishDialog(spec, choice.value)}
              >
                {choice.label}
              </Button>
            ))
          ) : (
            <Button
              buttonRef={primaryRef}
              variant={spec.destructive ? 'danger' : 'primary'}
              disabled={spec.kind === 'prompt' && promptError !== null}
              onClick={() => resolveAs(true)}
            >
              {spec.confirmText}
            </Button>
          )
        }
      >
        {spec.kind === 'prompt' && (
          <Field name={spec.message}>
            <Input
              ariaLabel={spec.message}
              value={draft}
              onChange={(value) => {
                setTouched(true);
                setDraft(spec.normalizeInput ? spec.normalizeInput(value) : value);
              }}
              placeholder={spec.placeholder}
              inputRef={inputRef}
              onKeyDown={(e) => {
                if (e.key === 'Enter') resolveAs(true);
              }}
            />
          </Field>
        )}
      </DialogCard>
    </div>
  );
}
