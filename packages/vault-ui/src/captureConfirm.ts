/** The owner's confirmation of one captured login: busy, the refusal and the write. Nothing is saved on its own. */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { saveCapturedLogin, type CaptureWriter } from "./capture.js";
import { errorText } from "./engine.js";
import { createStore } from "./requestQueue.js";
import type { CapturedLogin, Collection, ItemSummary } from "./vault.js";

export type CaptureError = { reason: "no_collection" } | { reason: "other"; message: string };

export function createCaptureConfirm(engine: CaptureWriter, onSaved: () => void) {
  const store = createStore<{ busy: boolean; error: CaptureError | undefined }>({ busy: false, error: undefined });
  return {
    getState: store.get,
    subscribe: store.subscribe,
    /** Writes the capture. After a save the host takes the capture away; the same controller serves the next one. */
    confirm: async (capture: CapturedLogin, items: readonly ItemSummary[], collections: readonly Collection[]): Promise<void> => {
      store.set({ busy: true, error: undefined });
      try {
        const saved = await saveCapturedLogin(capture, items, collections, engine);
        if ("error" in saved) {
          store.set({ busy: false, error: { reason: "no_collection" } });
          return;
        }
        onSaved();
        store.set({ busy: false, error: undefined });
      } catch (e) {
        store.set({ busy: false, error: { reason: "other", message: errorText(e) } });
      }
    },
  };
}

/** `createCaptureConfirm` for a React view. `engine` is read once. */
export function useCaptureConfirm(
  { capture, items, collections, engine, onSaved }:
  { capture: CapturedLogin; items: readonly ItemSummary[]; collections: readonly Collection[]; engine: CaptureWriter; onSaved: () => void },
) {
  const saved = useRef(onSaved);
  useEffect(() => {
    saved.current = onSaved;
  }, [onSaved]);
  const [controller] = useState(() => createCaptureConfirm(engine, () => saved.current()));
  const state = useSyncExternalStore(controller.subscribe, controller.getState);
  return { ...state, confirm: () => controller.confirm(capture, items, collections) };
}
