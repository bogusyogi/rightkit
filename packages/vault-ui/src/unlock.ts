/**
 * Creating or unlocking a vault. The typed password goes to the engine and is dropped as soon as the call returns,
 * whatever the answer, unless the engine only asks for the Secret Key too. A new account's recovery kit is held until
 * the owner acknowledges it. Refusals come out as reasons; the app words them.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { EngineError, errorText } from "./engine.js";
import type { VaultClient, VaultStatus } from "./vault.js";

export type DeviceRefusal = "cancelled" | "denied" | "invalidated" | "busy" | "unavailable";

export type UnlockError =
  | { reason: "mismatch" }
  | { reason: "wrong" }
  | { reason: "device"; refusal: DeviceRefusal }
  | { reason: "other"; message: string };

const DEVICE_REFUSALS: Readonly<Record<string, DeviceRefusal | undefined>> = {
  device_cancelled: "cancelled",
  device_denied: "denied",
  device_invalidated: "invalidated",
  device_busy: "busy",
  device_unavailable: "unavailable",
  device_not_enabled: "unavailable",
  device_no_verification: "unavailable",
  device_unsupported: "unavailable",
};

export interface UnlockSources {
  vault: Pick<VaultClient, "create" | "unlock" | "unlockDevice">;
  status: VaultStatus;
  onUnlocked: () => void;
}

export interface UnlockState {
  password: string;
  confirm: string;
  secretKey: string;
  needKey: boolean;
  error: UnlockError | undefined;
  busy: boolean;
  deviceBusy: boolean;
  kit: { account: string; secret_key: string } | undefined;
}

export function createUnlock({ vault, status, onUnlocked }: UnlockSources) {
  let state: UnlockState = {
    password: "",
    confirm: "",
    secretKey: "",
    needKey: status.exists && !status.has_secret_key,
    error: undefined,
    busy: false,
    deviceBusy: false,
    kit: undefined,
  };
  const listeners = new Set<() => void>();
  const set = (patch: Partial<UnlockState>) => {
    state = { ...state, ...patch };
    for (const listener of listeners) listener();
  };

  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    setPassword: (password: string) => set({ password }),
    setConfirm: (confirm: string) => set({ confirm }),
    setSecretKey: (secretKey: string) => set({ secretKey }),
    /** Creates the vault when `creating`, else unlocks it. Two differing passwords make no call. */
    submit: async (creating: boolean) => {
      const { password, confirm, secretKey, needKey } = state;
      set({ error: undefined });
      if (creating && password !== confirm) {
        set({ error: { reason: "mismatch" } });
        return;
      }
      set({ busy: true });
      let keepTyped = false;
      try {
        if (creating) {
          set({ kit: await vault.create(password) });
        } else {
          await vault.unlock(password, needKey ? secretKey.trim() : undefined);
          onUnlocked();
        }
        set({ secretKey: "" });
      } catch (e) {
        keepTyped = e instanceof EngineError && e.code === "secret_key_needed";
        if (keepTyped) set({ needKey: true });
        const wrong = e instanceof EngineError && e.code === "unlock_failed";
        set({ error: wrong ? { reason: "wrong" } : { reason: "other", message: errorText(e) } });
      } finally {
        set(keepTyped ? { busy: false } : { password: "", confirm: "", busy: false });
      }
    },
    unlockWithDevice: async () => {
      set({ error: undefined, deviceBusy: true });
      try {
        await vault.unlockDevice();
        onUnlocked();
      } catch (e) {
        const refusal = e instanceof EngineError ? DEVICE_REFUSALS[e.code] : undefined;
        set({ error: refusal ? { reason: "device", refusal } : { reason: "other", message: errorText(e) } });
      } finally {
        set({ deviceBusy: false });
      }
    },
    acknowledgeKit: () => {
      set({ kit: undefined });
      onUnlocked();
    },
  };
}

/** What the unlock screen offers for this status and what is typed. */
export function unlockEligibility(status: VaultStatus, typed: Pick<UnlockState, "password" | "busy" | "deviceBusy">) {
  const creating = !status.exists;
  return {
    creating,
    deviceOffered: !creating && status.device_unlock?.state === "enrolled",
    /** The platform's name for its device unlock, empty when it gives none. */
    mechanism: status.device_unlock?.mechanism?.trim() || "",
    canSubmit: !typed.busy && !typed.deviceBusy && typed.password.length > 0,
  };
}

/** `createUnlock` for a React view. `status` is read once, when the view opens. */
export function useUnlock(sources: UnlockSources) {
  const unlockedRef = useRef(sources.onUnlocked);
  useEffect(() => {
    unlockedRef.current = sources.onUnlocked;
  }, [sources.onUnlocked]);
  const [unlock] = useState(() => createUnlock({ ...sources, onUnlocked: () => unlockedRef.current() }));
  const state = useSyncExternalStore(unlock.subscribe, unlock.getState);
  const { setPassword, setConfirm, setSecretKey, submit, unlockWithDevice, acknowledgeKit } = unlock;
  return { ...state, ...unlockEligibility(sources.status, state), setPassword, setConfirm, setSecretKey, submit, unlockWithDevice, acknowledgeKit };
}
