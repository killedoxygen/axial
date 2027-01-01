import type { ComponentChildren, HTMLAttributes, JSX } from 'preact';
import { cn } from './cn';
import { OwnName } from './OwnName';

/* `page.css` has the distances, the heights of the lines and what a wide window is used for. */

type Attributes = Omit<HTMLAttributes<HTMLElement>, 'title' | 'class' | 'children'> & {
  class?: string;
  [data: `data-${string}`]: unknown;
};

export function Page({ class: cls, children, ...rest }: Attributes & { children?: ComponentChildren }): JSX.Element {
  return (
    <div class={cn('cp-page', cls)} {...(rest as object)}>
      {children}
    </div>
  );
}

/**
 * The tabs or the search of a page, and its tools at the right. The page's name stands in the top
 * bar. Only an instance or a project has its name here (`OwnName`).
 */
export function PageTop({
  note,
  tools,
  children,
}: {
  /** What has to be known before anything is done here. */
  note?: string;
  tools?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <header class="cp-top">
      {note && <p>{note}</p>}
      {children}
      <Tools>{tools}</Tools>
    </header>
  );
}

export function Hero({
  name,
  facts,
  children,
  ...rest
}: Attributes & { name: string; facts: ComponentChildren; children: ComponentChildren }): JSX.Element {
  return (
    <header class="cp-hero" {...(rest as object)}>
      <OwnName name={name} />
      <div class="cp-facts">{facts}</div>
      <div class="cp-hero-acts">{children}</div>
    </header>
  );
}

/** Filters at the left, actions at the right. */
export function Toolbar({
  filters,
  tools,
  children,
}: {
  /** It holds nothing but filters, under a search of its own: a smaller, quieter line. */
  filters?: boolean;
  tools?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <div class={cn('cp-toolbar', filters && 'cp-toolbar--filters')}>
      {children}
      <Tools>{tools}</Tools>
    </div>
  );
}

export function Section({
  title,
  beside,
  tools,
  class: cls,
  children,
  ...rest
}: Attributes & {
  title: ComponentChildren;
  /** How many there are, or the way to all of them. */
  beside?: ComponentChildren;
  tools?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <section class={cn('cp-section', cls)} {...(rest as object)}>
      <div class="cp-head">
        <h2>{title}</h2>
        {beside}
        <Tools>{tools}</Tools>
      </div>
      {children}
    </section>
  );
}

function Tools({ children }: { children?: ComponentChildren }): JSX.Element | null {
  return children ? <div class="cp-tools">{children}</div> : null;
}
