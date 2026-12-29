import type { ComponentChildren, JSX } from 'preact';
import { cn } from './cn';

/* What every page is made of. `page.css` holds the one distance between the parts, the heights of their lines and
   what a wide window is used for. */

type Attributes = Omit<JSX.HTMLAttributes<HTMLElement>, 'title' | 'class' | 'children'> & {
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

/** A page's first line: its name, or the tabs that are its views, and its tools at the right. */
export function PageTop({
  title,
  note,
  tools,
  children,
}: {
  title?: string;
  /** What has to be known before anything is done here. */
  note?: string;
  tools?: ComponentChildren;
  children?: ComponentChildren;
}): JSX.Element {
  return (
    <header class="cp-top">
      {title && (
        <div>
          <h1>{title}</h1>
          {note && <p>{note}</p>}
        </div>
      )}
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
      <h1 title={name}>{name}</h1>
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
