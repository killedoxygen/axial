import type { JSX } from 'preact';
import { useLayoutEffect, useRef, useState } from 'preact/hooks';
import { Button } from '../ui/Atoms';
import { holdEdge } from '../ui/motion';
import { ProjectBody } from './markdown';

/** A text that is only this much longer than its start stands there whole: the button would take as much room. */
const SPARE = 44;

/** What the author says, across the page. Its start is there at once, the rest opens in place. */
export function Reading({ body, title }: { body: string; title: string }): JSX.Element {
  const section = useRef<HTMLElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const settle = useRef<ReturnType<typeof holdEdge> | null>(null);
  const [open, setOpen] = useState(false);
  const [long, setLong] = useState(true);

  useLayoutEffect(() => {
    const text = box.current!.firstElementChild as HTMLElement;
    const measure = (): void => {
      const start = parseFloat(getComputedStyle(section.current!).getPropertyValue('--start'));
      setLong(text.offsetHeight > start + SPARE);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(text);
    return () => observer.disconnect();
  }, [body]);

  useLayoutEffect(() => {
    settle.current?.(!open);
    settle.current = null;
  }, [open]);

  const turn = (): void => {
    const below = section.current!.parentElement!.querySelectorAll<HTMLElement>(
      '.cp-reading > .cp-btn, .cp-reading ~ .cp-section',
    );
    settle.current = holdEdge(box.current!, [...below]);
    setOpen(!open);
  };

  return (
    <section ref={section} class="cp-reading" data-open={open} data-long={long}>
      <div
        ref={box}
        class="cp-reading-text"
        onFocusCapture={({ target }) => {
          // The keyboard reached a link in the part that is not shown yet.
          const edge = box.current!.getBoundingClientRect().bottom;
          if (long && !open && (target as Element).getBoundingClientRect().top >= edge) turn();
        }}
      >
        <ProjectBody body={body} title={title} />
      </div>
      {long && (
        <Button variant="secondary" onClick={turn}>
          {open ? 'Show less' : 'Read more'}
        </Button>
      )}
    </section>
  );
}
