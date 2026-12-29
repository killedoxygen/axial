import type { ComponentChildren, JSX } from 'preact';
import { createPortal } from 'preact/compat';

/**
 * The bar at the bottom of a page: what is chosen and what can be done with it, or how far a long job is. The list
 * above it ends higher, so its last rows can be scrolled clear.
 */
export function Tray({
  name,
  label,
  facts,
  quiet,
  children,
}: {
  /** What it is about, for assistive technology. */
  name: string;
  /** How many of what. Text, or the control that lists them. */
  label: ComponentChildren;
  facts?: ComponentChildren;
  /** What changes the choice: all of them, none of them. */
  quiet?: ComponentChildren;
  /** What to do with it. */
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <>
      <div class="cp-tray-room" aria-hidden="true" />
      {createPortal(
        <div class="cp-tray-place" aria-live="polite">
          <div class="cp-tray cp-pop" role="toolbar" aria-label={name}>
            {typeof label === 'string' ? <span class="cp-tray-label">{label}</span> : label}
            {facts}
            {quiet && <span class="cp-tray-quiet">{quiet}</span>}
            {children}
          </div>
        </div>,
        document.body,
      )}
    </>
  );
}
