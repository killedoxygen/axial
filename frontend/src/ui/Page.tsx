import type { ComponentChildren, HTMLAttributes, JSX } from 'preact';
import { cn } from './cn';
import { OwnName } from './OwnName';

/* What every page is made of. `page.css` holds the one distance between the parts, the heights of their lines and
   what a wide window is used for. */

type Attributes = Omit<HTMLAttributes<HTMLElement>, 'title' | 'class' | 'children'> & {
  class?: string;
  [data: `data-${string}`]: unknown;
};

/** A place: its first line, then what it holds. */
export function Page({ class: cls, children, ...rest }: Attributes & { children?: ComponentChildren }): JSX.Element {
  return (
    <div class={cn('cp-page', cls)} {...(rest as object)}>
      {children}
    </div>
  );
}

/**
 * A page's first line: the tabs that are its views or what searches it, and its tools at the right. What the page is
 * called stands in the bar above and is not said again; only a thing has a name of its own here (`OwnName`).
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

/** The first lines of a place with a world behind them: the instance's name, what is known about it and the way in. */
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

/** The line above a list: what narrows it at the left, what is done with it at the right. */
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

/** A part of a page under a name of its own. */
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
