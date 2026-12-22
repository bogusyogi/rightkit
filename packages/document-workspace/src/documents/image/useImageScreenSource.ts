// Screen-sized picture for the image viewer. The webview shows TIFF and HEIC only where the system
// has a codec for it, so those are decoded natively. Very large pictures are decoded at the size the
// screen needs, so the first paint is quick. This picture is for display only: saves, copies, prints
// and edits always use the full-size picture, which the viewer loads on demand (see
// `loadFullDetail` in media-ui). A hidden tab drops its decoded picture, so it holds no pixels.
import { useEffect, useState } from "react";
import { decodeImageView, imageErrorMessage, type ImagePixelSize } from "./imageCommands.js";

/** Pictures with more pixels than this are decoded at screen size first. */
export const LARGE_IMAGE_PIXELS = 16_000_000;

/** Formats the webview cannot show on every system; they are always decoded natively. */
const NATIVE_DECODE_EXTENSIONS = new Set(["tif", "tiff", "heic", "heif"]);

/**
 * The longest edge the native decoder is asked for to get the full-size picture. The decoder clamps
 * this to the source's own size, so a request this large always gives every pixel up to its limit.
 */
export const FULL_DETAIL_EDGE = 16_384;

export interface ImageScreenSource {
  /** Screen-size PNG for display, or null when the host should use the file's own URL. */
  displaySrc: string | null;
  /** Pixel size of the source image, once a decode has reported it. */
  sourceSize: ImagePixelSize | null;
  /** A plain-words failure to show over the picture. Null when nothing failed. */
  error: string | null;
}

export interface UseImageScreenSourceArgs {
  path: string;
  /** False for a background tab: the decoded picture is released. */
  active: boolean;
  /** Pixel size the viewer reports for the picture on screen, once it has loaded. */
  browserSize: ImagePixelSize | null;
}

interface Slot {
  forPath: string;
  displaySrc: string | null;
  sourceSize: ImagePixelSize | null;
  error: string | null;
}

const NOTHING: ImageScreenSource = { displaySrc: null, sourceSize: null, error: null };

/** Whether the file must be decoded natively, from its extension alone. */
export function needsNativeDecode(path: string): boolean {
  const extension = path.split(".").pop()?.toLowerCase() ?? "";
  return NATIVE_DECODE_EXTENSIONS.has(extension);
}

/** The longest edge the screen can show at this device pixel ratio, clamped to a sane range. */
export function screenEdge(): number {
  const ratio = window.devicePixelRatio || 1;
  const longest = Math.max(window.screen.width, window.screen.height);
  return Math.min(4096, Math.max(1024, Math.round(longest * ratio)));
}

export function useImageScreenSource({
  path,
  active,
  browserSize,
}: UseImageScreenSourceArgs): ImageScreenSource {
  const [slot, setSlot] = useState<Slot | null>(null);
  const current = slot && slot.forPath === path ? slot : null;
  // Once a decode has reported the source size, that size decides: the picture on screen may then be
  // the smaller decoded copy, and judging by it would switch the decode off again.
  const sourceSize = current?.sourceSize ?? null;
  const measured = sourceSize ?? browserSize;
  const large = measured !== null && measured.width * measured.height > LARGE_IMAGE_PIXELS;
  const needed = active && (needsNativeDecode(path) || large);
  const displayEdge = screenEdge();

  useEffect(() => {
    if (!needed) {
      setSlot(null);
      return;
    }
    let alive = true;
    decodeImageView(path, displayEdge)
      .then((view) => {
        if (!alive) return;
        setSlot({ forPath: path, displaySrc: view.dataUrl, sourceSize: view.sourceSize, error: null });
      })
      .catch((error: unknown) => {
        if (!alive) return;
        setSlot((previous) => ({
          forPath: path,
          displaySrc: null,
          sourceSize: previous && previous.forPath === path ? previous.sourceSize : null,
          error: imageErrorMessage(error),
        }));
      });
    return () => {
      alive = false;
    };
  }, [needed, path, displayEdge]);

  if (!current) return NOTHING;
  return { displaySrc: current.displaySrc, sourceSize: current.sourceSize, error: current.error };
}
