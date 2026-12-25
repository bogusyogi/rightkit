// The Models section over a shared model store: every model is shared, so none is removed or activated here.
import { formatBytes } from "./core.js";
import type { ModelStatus, ModelStoreStatus } from "./model-store.js";
import type { ModelEntry, ModelsBackend } from "./types.js";

/** What the section says; the words are the app's. */
export interface ModelStoreBackendText {
  /** Under a model that is on disk; `size` is already formatted. */
  ready(size: string): string;
  partial: string;
  missing: string;
  /** Refusals, shown when the store cannot do what was asked. */
  noDownload: string;
  noCancel: string;
  noRemove: string;
}

export interface ModelStoreBackendOptions {
  status(): Promise<ModelStoreStatus>;
  /** Downloads or repairs one model. */
  ensure(id: string): Promise<unknown>;
  text: ModelStoreBackendText;
}

/** `status` and `ensure` over the model store commands of a Tauri shell. */
export function modelStoreCommands(
  invoke: <T>(command: string, args?: Record<string, unknown>) => Promise<T>,
): Pick<ModelStoreBackendOptions, "status" | "ensure"> {
  return {
    status: () => invoke<ModelStoreStatus>("model_store_status", { deep: false }),
    ensure: (id) => invoke<ModelStoreStatus>("model_store_ensure", { modelId: id }),
  };
}

function toEntry(model: ModelStatus, text: ModelStoreBackendText): ModelEntry {
  return {
    id: model.id,
    label: model.label,
    description: model.state === "ready" ? text.ready(formatBytes(model.bytesOnDisk)) : model.state === "partial" ? text.partial : text.missing,
    sizeBytes: model.sizeHintBytes,
    state: model.inProgress ? "downloading" : model.state === "ready" ? "installed" : "missing",
    active: false,
    shared: true,
    removable: false,
  };
}

/** The store's API has no per-model remove or cancel, so both refuse. */
export function createModelStoreBackend({ status, ensure, text }: ModelStoreBackendOptions): ModelsBackend {
  return {
    async list() {
      return (await status()).models.map((model) => toEntry(model, text));
    },
    async install(id) {
      const model = (await status()).models.find((entry) => entry.id === id);
      if (model && !model.canDownload && model.state !== "ready") throw new Error(text.noDownload);
      await ensure(id);
    },
    async cancel() {
      throw new Error(text.noCancel);
    },
    async remove() {
      throw new Error(text.noRemove);
    },
  };
}
