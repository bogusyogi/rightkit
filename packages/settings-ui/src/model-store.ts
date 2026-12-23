// Shared model store IPC shapes. The shell serializes these as camelCase; the wire names are the contract.

export type ModelEntryState = "ready" | "partial" | "missing" | "in_progress";

export interface ModelStatus {
  id: string;
  label: string;
  version: string;
  state: ModelEntryState;
  dir: string;
  filesOk: number;
  filesTotal: number;
  /** Relative paths still needing (re-)download. */
  needed: string[];
  bytesOnDisk: number;
  sizeHintBytes: number;
  canDownload: boolean;
  requiresAuth: boolean;
  /** False when the gated worker has no token configured — the UI explains
   *  the download endpoint isn't set up instead of showing a bare 401. */
  downloadConfigured: boolean;
  inProgress: boolean;
}

export interface ModelStoreStatus {
  storeRoot: string;
  effectiveModelDir: string | null;
  /** "settings" | "shared_store" | "other_app" | "app_seed" | "none" */
  effectiveSource: string;
  models: ModelStatus[];
  /** App whose copy of the model is used in place, when none is in the shared store. */
  foundIn?: string | null;
}
