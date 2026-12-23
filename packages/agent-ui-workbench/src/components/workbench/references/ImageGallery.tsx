import { memo } from "react";

import Icon from "@rightkit/agent-ui-core/components/Icon";
import ImageZoomViewer from "./ImageZoomViewer.js";
import { useImageGallery } from "./useImageGallery.js";
import type { ReferenceObject } from "@rightkit/agent-ui-core/lib/types/references";

// Image-gallery view of image references. Shows up to GALLERY_VISIBLE_LIMIT
// thumbnails; opens the `ImageZoomViewer` on click. Useful for transcripts
// where multiple image references appear together.

const defaultClassNames = {
  tile: "h-full w-full overflow-hidden rounded-lg border border-line bg-bg focus:outline focus:outline-2 focus:outline-accent",
  fallback: "flex h-full w-full items-center justify-center bg-panel-2 text-text-3",
  more: "grid h-16 w-16 place-items-center rounded-lg border border-line bg-panel text-[12px] text-text-3",
};

export interface ImageGalleryProps {
  references: ReferenceObject[];
  onRemove?: (id: string) => void;
  classNames?: Partial<typeof defaultClassNames>;
}

function ImageGalleryImpl({ references, onRemove, classNames }: ImageGalleryProps) {
  const look = { ...defaultClassNames, ...classNames };
  const { images, visible, overflow, zoomImage, openZoom, closeZoom } = useImageGallery(references);
  if (images.length === 0) return null;

  return (
    <fieldset data-image-gallery="true" className="flex flex-wrap gap-1.5">
      <legend className="sr-only">Image references</legend>
      {visible.map((ref, index) => (
        <div key={ref.id} className="group relative h-16 w-16">
          <button
            type="button"
            onClick={() => openZoom(index)}
            aria-label={`Open ${ref.filename ?? ref.destination}`}
            className={look.tile}
          >
            {ref.previewUrl ? (
              <img
                src={ref.previewUrl}
                alt={ref.filename ?? ref.destination}
                className="h-full w-full object-cover"
                loading="lazy"
              />
            ) : (
              <span className={look.fallback}>
                <Icon name="image" size={18} />
              </span>
            )}
          </button>
          {onRemove ? (
            <button
              type="button"
              aria-label={`Remove ${ref.filename ?? ref.destination}`}
              onClick={(event) => {
                event.stopPropagation();
                onRemove(ref.id);
              }}
              className="absolute right-1 top-1 grid h-6 w-6 cursor-pointer place-items-center rounded-full border border-line bg-panel text-text-3 opacity-0 hover:text-text group-hover:opacity-100 group-focus-within:opacity-100"
            >
              <Icon name="close" size={10} />
            </button>
          ) : null}
        </div>
      ))}
      {overflow > 0 ? (
        <span
          role="status"
          aria-label={`${overflow} more image references`}
          title={`${overflow} more image references`}
          className={look.more}
        >
          +{overflow}
        </span>
      ) : null}
      {zoomImage ? (
        <ImageZoomViewer
          open
          src={zoomImage.previewUrl ?? zoomImage.destination}
          alt={zoomImage.filename ?? zoomImage.destination}
          caption={zoomImage.filename}
          onClose={closeZoom}
        />
      ) : null}
    </fieldset>
  );
}

export const ImageGallery = memo(ImageGalleryImpl);
export default ImageGallery;
