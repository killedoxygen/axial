import type { ComponentChildren, JSX } from 'preact';
import { useEffect } from 'preact/hooks';
import { Sound } from '../app/sound';
import { Fact, IconButton } from './Atoms';
import { Item } from './Item';
import { Modal } from './Modal';

/** One picture of many at full size. The arrows and the arrow keys go through them; the stage stays the same size. */
export function Viewer({
  title,
  line,
  pictures,
  at,
  onStep,
  onClose,
  tools,
  children,
}: {
  title: string;
  line?: string;
  /** Where each of them is. */
  pictures: string[];
  at: number;
  onStep: (at: number) => void;
  onClose: () => void;
  /** What can be done with this one. */
  tools?: ComponentChildren;
  /** What there is to say about it, over the picture. */
  children?: ComponentChildren;
}): JSX.Element {
  const previous = pictures[at - 1];
  const next = pictures[at + 1];
  useEffect(() => {
    for (const neighbor of [previous, next]) if (neighbor) new Image().src = neighbor;
  }, [previous, next]);
  const step = (by: 1 | -1): void => {
    if (!pictures[at + by]) return;
    Sound.ui('flip');
    onStep(at + by);
  };
  return (
    <Modal
      label={title}
      class="cp-viewer cp-pop"
      onClose={onClose}
      onKeyDown={(event: KeyboardEvent) => {
        if (event.key === 'ArrowLeft') step(-1);
        if (event.key === 'ArrowRight') step(1);
      }}
    >
      <div class="cp-viewer-bar">
        <Item title={title} tip={title} line={line} />
        <div class="cp-acts">
          {pictures.length > 1 && (
            <Fact>
              {at + 1} of {pictures.length}
            </Fact>
          )}
          {tools}
          <IconButton icon="x" tooltip="Close" onClick={onClose} />
        </div>
      </div>
      {children}
      <div class="cp-viewer-stage">
        <img key={pictures[at]} src={pictures[at]} alt={title} />
        {previous && (
          <IconButton
            class="cp-viewer-step"
            icon="chevron-left"
            variant="overlay"
            tooltip="Previous"
            onClick={() => step(-1)}
          />
        )}
        {next && (
          <IconButton
            class="cp-viewer-step cp-viewer-step--next"
            icon="chevron-right"
            variant="overlay"
            tooltip="Next"
            onClick={() => step(1)}
          />
        )}
      </div>
    </Modal>
  );
}
