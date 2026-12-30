import type { JSX } from 'preact';
import { useState } from 'preact/hooks';
import { Picture } from '../ui/Art';
import { Chip } from '../ui/Atoms';
import { Viewer } from '../ui/Viewer';
import type { GalleryImage } from '../generated/GalleryImage';

/** So many stand in a row across the page; a smaller page has room for the first four or three. */
const SHOWN = 5;
const ROOM = 3;

/** The project's first pictures. One opens at full size, and from there all of them can be gone through. */
export function Gallery({ project, images }: { project: string; images: GalleryImage[] }): JSX.Element {
  const [open, setOpen] = useState<number | null>(null);
  const shown = images.slice(0, SHOWN);
  return (
    <div class="cp-content-gallery">
      {shown.map((one, index) => (
        <button
          key={one.url}
          type="button"
          class="cp-wide"
          aria-label={one.title ?? `Picture ${index + 1} of ${images.length}`}
          title={one.title}
          onClick={() => setOpen(index)}
        >
          <Picture url={one.url} />
          {index >= ROOM - 1 && images.length > index + 1 && <Chip>+{images.length - index - 1}</Chip>}
        </button>
      ))}
      {open !== null && images[open] && (
        <Viewer
          title={images[open].title || project}
          pictures={images.map((image) => image.url)}
          at={open}
          onStep={setOpen}
          onClose={() => setOpen(null)}
        />
      )}
    </div>
  );
}
