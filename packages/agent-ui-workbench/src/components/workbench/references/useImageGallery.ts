import { useCallback, useState } from "react";
import type { ReferenceObject } from "@rightkit/agent-ui-core/lib/types/references";

const GALLERY_VISIBLE_LIMIT = 6;

/** Which image references a gallery shows, how many overflow, and the zoomed one. */
export function useImageGallery(references: ReferenceObject[]) {
  const [zoomIndex, setZoomIndex] = useState<number | null>(null);

  const images = references.filter(
    (ref) => ref.kind === "image" && (ref.previewUrl || ref.destination),
  );
  const openZoom = useCallback((index: number) => setZoomIndex(index), []);
  const closeZoom = useCallback(() => setZoomIndex(null), []);
  const visible = images.slice(0, GALLERY_VISIBLE_LIMIT);
  const overflow = images.length - visible.length;
  const zoomImage = zoomIndex !== null ? images[zoomIndex] : null;

  return { images, visible, overflow, zoomImage, openZoom, closeZoom };
}
