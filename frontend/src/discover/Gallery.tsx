import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { Picture } from '../ui/Art';
import { IconButton } from '../ui/Atoms';
import { Modal, ModalContent } from '../ui/Modal';
import type { GalleryImage } from '../generated/GalleryImage';

const SHOWN = 4;

const nameOf = (images: GalleryImage[], index: number): string =>
  images[index]?.title ?? `Picture ${index + 1} of ${images.length}`;

/** The project's first pictures. One opens at full size, and from there all of them can be gone through. */
export function Gallery({ images }: { images: GalleryImage[] }): JSX.Element {
  const [open, setOpen] = useState<number | null>(null);
  const shown = images.slice(0, SHOWN);
  const image = open === null ? undefined : images[open];
  const step = (by: number): void => {
    if (open !== null && images[open + by]) setOpen(open + by);
  };
  return (
    <div class="cp-content-gallery" style={{ '--n': shown.length }}>
      {shown.map((one, index) => (
        <button
          key={one.url}
          type="button"
          class="cp-wide"
          aria-label={nameOf(images, index)}
          title={one.title}
          onClick={() => setOpen(index)}
        >
          <Picture url={one.url} />
          {index === SHOWN - 1 && images.length > SHOWN && <span>+{images.length - SHOWN}</span>}
        </button>
      ))}
      {open !== null && image && (
        <Modal open onOpenChange={(next) => !next && setOpen(null)}>
          <ModalContent
            className="cp-content-lightbox"
            aria-label={nameOf(images, open)}
            onKeyDown={(event: KeyboardEvent) => {
              if (event.key === 'ArrowLeft') step(-1);
              if (event.key === 'ArrowRight') step(1);
            }}
          >
            <img key={image.url} src={image.url} alt={image.title ?? ''} />
            {open > 0 && (
              <IconButton
                class="cp-content-lightbox-prev"
                icon="chevron-left"
                variant="overlay"
                size={36}
                tooltip="Previous"
                onClick={() => step(-1)}
              />
            )}
            {open < images.length - 1 && (
              <IconButton
                class="cp-content-lightbox-next"
                icon="chevron-right"
                variant="overlay"
                size={36}
                tooltip="Next"
                onClick={() => step(1)}
              />
            )}
            {image.title && <p>{image.title}</p>}
          </ModalContent>
        </Modal>
      )}
    </div>
  );
}
