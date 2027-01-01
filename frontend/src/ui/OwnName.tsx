import type { JSX } from 'preact';
import { signal } from '@preact/signals';
import { useEffect, useRef } from 'preact/hooks';

/** The name of what the page shows, while its large one is scrolled out of sight. */
export const nameOutOfSight = signal<string | null>(null);

/** The large name of an instance or project. Once it is scrolled away, the top bar says it. */
export function OwnName({ name }: { name: string }): JSX.Element {
  const ref = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    const watch = new IntersectionObserver(([entry]) => {
      nameOutOfSight.value = entry!.isIntersecting ? null : name;
    });
    watch.observe(ref.current!);
    return () => {
      watch.disconnect();
      nameOutOfSight.value = null;
    };
  }, [name]);
  return (
    <h1 ref={ref} title={name}>
      {name}
    </h1>
  );
}
