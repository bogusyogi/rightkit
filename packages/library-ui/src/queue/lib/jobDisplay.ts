import type { Kind, Stage } from "../contract.js";

export type JobCategory = "media" | "social" | "document" | "web" | "other";

// Stages where a job is in flight. Settled stages are done, error and cancelled;
// `queued` waits for the engine and is active only when the caller opts in.
export function isActiveStage(stage: Stage, options: { includeQueued?: boolean } = {}): boolean {
  const settled = options.includeQueued ? ["done", "error", "cancelled"] : ["done", "error", "cancelled", "queued"];
  return !settled.includes(stage);
}

export function categoryForKind(kind: Kind): JobCategory {
  switch (kind) {
    case "youtube":
    case "tiktok":
    case "reel":
    case "video_url":
    case "media_url":
    case "facebook":
      return "media";
    case "instagram_post":
    case "carousel":
    case "threads":
      return "social";
    case "local_file":
      return "document";
    case "article":
      return "web";
    default:
      return "other";
  }
}

/** What a local file is by its extension: an image, a PDF, or neither (it is transcribed). */
export function localFileType(kind: Kind, input: string): "image" | "pdf" | null {
  if (kind !== "local_file") return null;
  if (/\.(png|jpe?g|webp|gif|bmp|tiff?)$/i.test(input)) return "image";
  return /\.pdf$/i.test(input) ? "pdf" : null;
}
