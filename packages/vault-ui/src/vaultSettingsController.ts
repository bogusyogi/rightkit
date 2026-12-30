/**
 * The vault security settings, driven: device unlock, the master password change and the account defaults. All policy
 * and key wrapping live in the engine. A typed password leaves state after every attempt. The app supplies the words.
 */
import { useRef } from "react";
import { readDefaultChoices, toAccountDefaults, toDefaultChoice, type DefaultChoice, type DefaultChoices, type DefaultsClient } from "./defaults.js";
import type { ViewGuard } from "./records.js";
import { createStore, useController } from "./requestQueue.js";
import { changeConfirmedPassword, type DeviceUnlockState, type VaultClient } from "./vault.js";

export interface SettingsNote {
  tone: "info" | "bad";
  text: string;
}

/** What may be done about device unlock in a state: nothing where the device cannot or does not offer it. */
export function deviceUnlockAction(state: DeviceUnlockState | undefined): "enroll" | "unenroll" | undefined {
  if (state === "enrolled") return "unenroll";
  return state === "available" || state === "invalidated" ? "enroll" : undefined;
}

export interface DeviceUnlockOptions {
  vault: Pick<VaultClient, "enrollDevice" | "unenrollDevice">;
  guard: ViewGuard;
  words: { failed: string; done: (enabled: boolean) => string };
  onChanged: () => void;
}

export interface DeviceUnlockViewState {
  busy: boolean;
  notice: SettingsNote | undefined;
}

export function createDeviceUnlock({ vault, guard, words, onChanged }: DeviceUnlockOptions) {
  const store = createStore<DeviceUnlockViewState>({ busy: false, notice: undefined });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: () => {},
    toggle: async (enable: boolean) => {
      store.set({ busy: true, notice: undefined });
      await guard(async () => {
        await (enable ? vault.enrollDevice() : vault.unenrollDevice());
        store.set({ notice: { tone: "info", text: words.done(enable) } });
        onChanged();
      }, (message) => store.set({ notice: { tone: "bad", text: message || words.failed } }));
      store.set({ busy: false });
    },
  };
}

export type DeviceUnlockController = ReturnType<typeof createDeviceUnlock>;

/** Device unlock for one view. The options are read when the view mounts; `onChanged` is always the latest. */
export function useDeviceUnlock(options: DeviceUnlockOptions) {
  const changed = useRef(options.onChanged);
  changed.current = options.onChanged;
  return useController<DeviceUnlockViewState, DeviceUnlockController>(() => createDeviceUnlock({ ...options, onChanged: () => changed.current() }));
}

export interface PasswordChangeOptions {
  vault: Pick<VaultClient, "changePassword">;
  guard: ViewGuard;
  words: { failed: string; mismatch: string; changed: string };
  onChanged: () => void;
}

export interface PasswordChangeState {
  current: string;
  password: string;
  confirmation: string;
  busy: boolean;
  notice: SettingsNote | undefined;
}

export function createPasswordChange({ vault, guard, words, onChanged }: PasswordChangeOptions) {
  const store = createStore<PasswordChangeState>({ current: "", password: "", confirmation: "", busy: false, notice: undefined });
  const drop = () => store.set({ current: "", password: "", confirmation: "" });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {},
    stop: drop,
    setCurrent: (current: string) => store.set({ current }),
    setPassword: (password: string) => store.set({ password }),
    setConfirmation: (confirmation: string) => store.set({ confirmation }),
    ready: () => store.get().current.length > 0 && store.get().password.length > 0 && store.get().confirmation.length > 0,
    submit: async () => {
      store.set({ busy: true, notice: undefined });
      const { current, password, confirmation } = store.get();
      await guard(async () => {
        // The typed passwords leave state on success and on refusal alike.
        const changed = await changeConfirmedPassword((next) => vault.changePassword(current, next), password, confirmation, drop);
        if (!changed) { store.set({ notice: { tone: "bad", text: words.mismatch } }); return; }
        store.set({ notice: { tone: "info", text: words.changed } });
        onChanged();
      }, (message) => store.set({ notice: { tone: "bad", text: message || words.failed } }));
      store.set({ busy: false });
    },
  };
}

export type PasswordChangeController = ReturnType<typeof createPasswordChange>;

/** The password change for one view. The options are read when the view mounts; `onChanged` is always the latest. */
export function usePasswordChange(options: PasswordChangeOptions) {
  const changed = useRef(options.onChanged);
  changed.current = options.onChanged;
  return useController<PasswordChangeState, PasswordChangeController>(() => createPasswordChange({ ...options, onChanged: () => changed.current() }));
}

export interface AccountDefaultsOptions {
  vault: Pick<VaultClient, "collections" | "list">;
  defaults: Pick<DefaultsClient, "get" | "set">;
  guard: ViewGuard;
  words: { failed: string; saved: string };
}

export interface AccountDefaultsState {
  /** Undefined until the collections, items and current defaults have all been read. */
  options: DefaultChoices | undefined;
  chosen: DefaultChoice;
  busy: boolean;
  notice: SettingsNote | undefined;
}

export function createAccountDefaults({ vault, defaults, guard, words }: AccountDefaultsOptions) {
  const store = createStore<AccountDefaultsState>({ options: undefined, chosen: { collection: "", card: "", identity: "" }, busy: false, notice: undefined });
  let epoch = 0;
  const failed = (message: string) => store.set({ notice: { tone: "bad", text: message || words.failed } });
  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {
      const mine = ++epoch;
      const reads = { collections: () => vault.collections(), items: () => vault.list(), current: () => defaults.get() };
      void readDefaultChoices(guard, reads, failed).then((read) => {
        if (mine !== epoch || !read) return;
        store.set({ options: read, chosen: read.chosen });
      });
    },
    stop: () => { epoch += 1; },
    choose: (field: keyof DefaultChoice, value: string) => store.set({ chosen: { ...store.get().chosen, [field]: value } }),
    save: async () => {
      store.set({ busy: true, notice: undefined });
      const next = await guard(() => defaults.set(toAccountDefaults(store.get().chosen)), failed);
      store.set({ busy: false });
      if (next) store.set({ chosen: toDefaultChoice(next), notice: { tone: "info", text: words.saved } });
    },
  };
}

export type AccountDefaultsController = ReturnType<typeof createAccountDefaults>;

export const useAccountDefaults = (options: AccountDefaultsOptions) => useController<AccountDefaultsState, AccountDefaultsController>(() => createAccountDefaults(options));
