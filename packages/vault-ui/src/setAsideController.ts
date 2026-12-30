/**
 * The way back for a device that was removed from the account, or a vault restored from a backup file: ask, move the
 * vault on this device aside, then the usual account form (`useAccountForm`), which is for a device with no vault. The
 * engine moves the files and deletes none. The app words the question, the answer and the refusal codes.
 */
import { EngineError } from "./engine.js";
import { createStore, useController } from "./requestQueue.js";
import type { SetAsideVault, VaultClient } from "./vault.js";

export interface SetAsideSources {
  vault: Pick<VaultClient, "setAside">;
  /**
   * The engine was asked: read the vault's state again, also after a refusal. With no vault here the account form is
   * next.
   */
  onChanged: () => void;
}

export interface SetAsideState {
  step: "idle" | "asking" | "moving" | "done";
  /** Where the vault went, and whether the server may lack something of it. Set at `done`. */
  moved: SetAsideVault | undefined;
  /** The engine's code. */
  refusal: string | undefined;
}

const IDLE: SetAsideState = { step: "idle", moved: undefined, refusal: undefined };

export function createSetAside({ vault, onChanged }: SetAsideSources) {
  const store = createStore<SetAsideState>(IDLE);
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    ask: (): void => {
      if (store.get().step === "idle") store.set({ step: "asking", refusal: undefined });
    },
    /** Leaves the question, or closes what `done` shows. A move under way goes on. */
    cancel: (): void => {
      if (store.get().step !== "moving") store.set(IDLE);
    },
    /** Acts once, and only on a question that is open. */
    confirm: async (): Promise<void> => {
      if (store.get().step !== "asking") return;
      store.set({ step: "moving" });
      try {
        const moved = await vault.setAside();
        store.set({ step: "done", moved });
      } catch (e) {
        store.set({ step: "idle", refusal: e instanceof EngineError ? e.code : "failed" });
      }
      onChanged();
    },
  };
}

/** `createSetAside` for a React view. Keep it above the lock screen, which goes away with the vault. */
export function useSetAside(sources: SetAsideSources) {
  return useController<SetAsideState, ReturnType<typeof createSetAside>>(() => createSetAside(sources));
}
