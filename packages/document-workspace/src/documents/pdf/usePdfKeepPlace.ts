import { useCallback, useEffect, useLayoutEffect, useRef, type MutableRefObject } from "react";

/** The spot at the top edge of the view: a page, and how far into it, as a share of its height. Above the page (in the gap) it is in pixels. */
interface PdfPlace {
  page: number;
  share: number;
  gap: number;
}

interface PdfKeepPlaceDeps {
  scrollRef: MutableRefObject<HTMLDivElement | null>;
  /** Page number to its slot; pages run from 1 without holes. */
  slotRefs: MutableRefObject<Map<number, HTMLElement>>;
  /** False until the document's pages exist. */
  ready: boolean;
  scale: number;
}

/** The first page whose bottom is below the top edge of the view. Pages are in order, so a search by halves is enough. */
export function pdfPlaceAtTop(root: HTMLElement, slots: Map<number, HTMLElement>): PdfPlace | null {
  const top = root.getBoundingClientRect().top;
  let low = 1;
  let high = slots.size;
  if (high === 0) return null;
  while (low < high) {
    const middle = (low + high) >> 1;
    const slot = slots.get(middle);
    if (!slot) return null;
    if (slot.getBoundingClientRect().bottom > top) high = middle;
    else low = middle + 1;
  }
  const rect = slots.get(low)?.getBoundingClientRect();
  if (!rect || rect.height <= 0) return null;
  const into = top - rect.top;
  return into >= 0 ? { page: low, share: into / rect.height, gap: 0 } : { page: low, share: 0, gap: into };
}

/**
 * Keeps the reader's place when the scale changes. The pages grow or shrink while `scrollTop` stays, so without this
 * a fit-to-width, a zoom or a window resize showed another page.
 * Call the returned function after a scroll made in code: its scroll event comes only after the next render.
 */
export function usePdfKeepPlace({ scrollRef, slotRefs, ready, scale }: PdfKeepPlaceDeps): () => void {
  const placeRef = useRef<PdfPlace | null>(null);

  // biome-ignore lint/correctness/useExhaustiveDependencies: refs arrive as stable hook params
  const notePlace = useCallback(() => {
    const root = scrollRef.current;
    if (root) placeRef.current = pdfPlaceAtTop(root, slotRefs.current) ?? placeRef.current;
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: refs arrive as stable hook params
  useEffect(() => {
    const root = scrollRef.current;
    if (!root || !ready) return;
    root.addEventListener("scroll", notePlace, { passive: true });
    return () => {
      root.removeEventListener("scroll", notePlace);
      placeRef.current = null;
    };
  }, [ready, notePlace]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: runs once for each new scale, after the pages took their new size
  useLayoutEffect(() => {
    const root = scrollRef.current;
    const place = placeRef.current;
    const rect = place && slotRefs.current.get(place.page)?.getBoundingClientRect();
    if (!root || !place || !rect) return;
    const by = rect.top + place.share * rect.height + place.gap - root.getBoundingClientRect().top;
    if (Math.abs(by) >= 1) root.scrollTop += by;
  }, [scale]);

  return notePlace;
}
