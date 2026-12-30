import type { ComponentChildren, JSX } from 'preact';
import type { ReactElement, ReactNode } from 'react';
import ReactMarkdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import { openExternalURL } from '../platform/native';

/** The part of the parsed text that is looked at here. */
interface TextNode {
  type: string;
  tagName?: string;
  value?: string;
  properties?: object;
  children?: TextNode[];
}

const HEADING = /^h[1-6]$/;
const words = (node: TextNode): string => node.value ?? (node.children ?? []).map(words).join('');
const hasWords = (node: TextNode): boolean => words(node).trim() !== '';

/** Leaves the words: no rules, pictures or HTML, nothing that only held those, and no second title. */
function onlyWords(title: string): () => (tree: TextNode) => void {
  const prune = (node: TextNode): void => {
    node.children = node.children?.filter((child) => {
      if (child.type === 'raw' || child.type === 'comment') return false;
      if (child.type !== 'element' || child.tagName === 'br' || child.tagName === 'input') return true;
      prune(child);
      return child.tagName === 'td' || child.tagName === 'th' || hasWords(child);
    });
  };
  return () => (tree) => {
    prune(tree);
    const first = tree.children?.find(hasWords);
    if (first && HEADING.test(first.tagName ?? '') && words(first).trim().toLowerCase() === title.toLowerCase())
      tree.children = tree.children?.filter((child) => child !== first);
  };
}

/**
 * Project descriptions are untrusted, author-written Markdown. ReactMarkdown
 * builds elements instead of using innerHTML; raw HTML and remote images stay
 * disabled, while GFM covers the syntax commonly used by content providers.
 */
export function ProjectBody({ body, title }: { body: string; title: string }): JSX.Element | null {
  if (!body.trim()) return null;

  return (
    <div class="cp-content-body">
      <ReactMarkdown
        remarkPlugins={[remarkGfm]}
        rehypePlugins={[onlyWords(title)]}
        skipHtml
        components={{
          a: MarkdownLink,
          h1: MajorHeading,
          h2: MajorHeading,
          h3: MinorHeading,
          h4: MinorHeading,
          h5: MinorHeading,
          h6: MinorHeading,
          img: () => null,
        }}
      >
        {body}
      </ReactMarkdown>
    </div>
  );
}

function MajorHeading({ children }: { children?: ReactNode }): ReactElement {
  return (<h3>{children as ComponentChildren}</h3>) as unknown as ReactElement;
}

function MinorHeading({ children }: { children?: ReactNode }): ReactElement {
  return (<h4>{children as ComponentChildren}</h4>) as unknown as ReactElement;
}

function MarkdownLink({ href, children }: { href?: string; children?: ReactNode }): ReactElement {
  const element =
    href && isExternalURL(href) ? (
      <ExternalLink href={href}>{children as ComponentChildren}</ExternalLink>
    ) : (
      <>{children as ComponentChildren}</>
    );
  return element as unknown as ReactElement;
}

function isExternalURL(value: string): boolean {
  return /^https?:\/\//i.test(value);
}

export function ExternalLink({
  href,
  label,
  children,
  class: className,
}: {
  href: string;
  label?: string;
  children?: ComponentChildren;
  class?: string;
}): JSX.Element {
  return (
    <a
      href={href}
      class={className}
      onClick={(event: MouseEvent) => {
        event.preventDefault();
        void openExternalURL(href);
      }}
    >
      {children ?? label ?? href}
    </a>
  );
}
