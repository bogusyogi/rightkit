import type { ImageSize } from "./imageViewerState.js";

/**
 * A refusal: the full-size pixels an output needs are not available, so nothing is written or
 * printed. The message is plain wording for the user.
 */
export class FullDetailError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "FullDetailError";
  }
}

/** Load state of the full-size pixels that saves, copies, prints and edits read. */
export interface FullDetailState {
  status: "idle" | "loading" | "ready" | "failed";
  /** The full-size picture, once loaded. */
  src: string | null;
  /** Plain-words reason, when `status` is "failed". */
  message: string | null;
}

export const FULL_DETAIL_IDLE: FullDetailState = { status: "idle", src: null, message: null };

export function fullDetailMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim()) return error.message;
  if (typeof error === "string" && error.trim()) return error;
  return "The picture could not be read.";
}

/** Natural pixel size of a loaded picture. Edits are recorded in these coordinates. */
export function measureImage(src: string): Promise<ImageSize> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () =>
      resolve({
        width: Math.max(1, img.naturalWidth || 1),
        height: Math.max(1, img.naturalHeight || 1),
      });
    img.onerror = () => reject(new FullDetailError("The full-size picture could not be read."));
    img.src = src;
  });
}
