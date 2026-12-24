/**
 * Creating or unlocking a vault. The typed password goes to the engine and is dropped as soon as the call returns,
 * whatever the answer, unless the engine only asks for the Secret Key too or the app keeps it for another try
 * (`keepTypedOnFailure`). A new account's recovery kit is held until the owner acknowledges it. Refusals come out as
 * reasons; the app words them.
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
  /** The engine client, or another host's with the same three calls. What an unlock answers is not read. */
  vault: Pick<VaultClient, "create"> & {
    unlock: (password: string, secretKey?: string) => Promise<unknown>;
    unlockDevice: () => Promise<unknown>;
  };
  /** Says whether an unlock must ask for the Secret Key. Not read when `needKey` is given. */
  status?: VaultStatus;
  /** Overrides what `status` says, for a host that always asks, or never does. */
  needKey?: boolean;
  /** A refused unlock or create leaves the typed values in place. By default they are dropped. */
  keepTypedOnFailure?: boolean;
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

/** A refusal's code. A host that is not the engine hands its own errors with a `code`. */
const codeOf = (e: unknown): string | undefined => {
  if (e instanceof EngineError) return e.code;
  const code = (e as { code?: unknown } | null | undefined)?.code;
  return typeof code === "string" ? code : undefined;
};

export function createUnlock({ vault, status, needKey: askKey, keepTypedOnFailure = false, onUnlocked }: UnlockSources) {
  let state: UnlockState = {
    password: "",
    confirm: "",
    secretKey: "",
    needKey: askKey ?? (status !== undefined && status.exists && !status.has_secret_key),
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
        const keyNeeded = codeOf(e) === "secret_key_needed";
        if (keyNeeded) set({ needKey: true });
        keepTyped = keepTypedOnFailure || keyNeeded;
        const wrong = codeOf(e) === "unlock_failed";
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

/** What the unlock screen offers for this status and what is typed. A host with no status offers a plain unlock. */
export function unlockEligibility(status: VaultStatus | undefined, typed: Pick<UnlockState, "password" | "busy" | "deviceBusy">) {
  const creating = status !== undefined && !status.exists;
  return {
    creating,
    deviceOffered: !creating && status?.device_unlock?.state === "enrolled",
    /** The platform's name for its device unlock, empty when it gives none. */
    mechanism: status?.device_unlock?.mechanism?.trim() || "",
    canSubmit: !typed.busy && !typed.deviceBusy && typed.password.length > 0,
  };
}

/** What the unlock screen offers besides unlocking. */
export function unlockOffers(status: VaultStatus | undefined) {
  const creating = status !== undefined && !status.exists;
  return {
    /** The device unlock of an existing vault stopped working and has to be set up again. */
    deviceInvalidated: !creating && status?.device_unlock?.state === "invalidated",
    /** Joining an account and restoring a backup are only possible on a device with no vault. */
    joinOffered: creating,
    restoreOffered: creating,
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
  return { ...state, ...unlockEligibility(sources.status, state), ...unlockOffers(sources.status), setPassword, setConfirm, setSecretKey, submit, unlockWithDevice, acknowledgeKit };
}
