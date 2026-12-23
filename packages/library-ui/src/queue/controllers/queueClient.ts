import type { DisplayJob, MediaSpec } from "../contract.js";

/** A native drag-drop event as the host's webview reports it. */
export interface QueueDropEvent {
  payload: { type: string; paths?: string[] };
}

/** The engine and shell calls of the queue, supplied by the host. */
export interface QueueClient {
  getJobs: () => Promise<DisplayJob[]>;
  /** `media` is omitted for dropped and picked files. */
  addJobs: (inputs: string[], media?: MediaSpec | null) => Promise<DisplayJob[]>;
  addPastedImage: (b64: string, ext: string) => Promise<DisplayJob[]>;
  /** Transcribes a saved download into its own record. */
  transcribeSavedMedia: (id: string) => Promise<DisplayJob>;
  removeJob: (id: string) => Promise<unknown>;
  cancelJob: (id: string) => Promise<unknown>;
  completeSignIn: (platform: string) => Promise<unknown>;
  releaseAuthBrowser: (platform: string) => Promise<unknown>;
  /** Native file picker for image, PDF and media files. */
  pickFiles: () => Promise<string[] | null | undefined>;
  onDragDrop: (listener: (event: QueueDropEvent) => void) => Promise<() => void>;
}
