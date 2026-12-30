/**
 * The account form of a device with no vault: a new account and vault, or an existing vault by signing in. The typed
 * passwords go to the engine, which decides everything, and are dropped when it succeeds. Refusals come out as the
 * engine's codes; the app words them.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { EngineError } from "./engine.js";
import type { AccountEntry, VaultClient } from "./vault.js";

export interface AccountSources {
  vault: Pick<VaultClient, "accountCreate" | "accountSignIn"> & { unlock: (password: string) => Promise<unknown> };
  /** The vault is here and open. */
  onUnlocked: () => void;
}

export interface AccountForm {
  email: string;
  accountPassword: string;
  password: string;
  confirm: string;
  code: string;
  /** The engine asked for the authenticator code. */
  codeWanted: boolean;
  /** The engine's code, or `mismatch` for two differing master passwords. */
  refusal: string | undefined;
  busy: boolean;
}

export type AccountField = "email" | "accountPassword" | "password" | "confirm" | "code";

const EMPTY: AccountForm = { email: "", accountPassword: "", password: "", confirm: "", code: "", codeWanted: false, refusal: undefined, busy: false };

export function createAccountForm({ vault, onUnlocked }: AccountSources) {
  let form: AccountForm = EMPTY;
  const listeners = new Set<() => void>();
  const set = (patch: Partial<AccountForm>) => {
    form = { ...form, ...patch };
    for (const listener of listeners) listener();
  };

  const entry = (): AccountEntry => ({
    email: form.email.trim(),
    account_password: form.accountPassword,
    password: form.password,
    ...(form.code.trim() ? { totp_code: form.code.trim() } : {}),
  });

  const run = async (work: () => Promise<void>) => {
    set({ busy: true, refusal: undefined });
    try {
      await work();
      set(EMPTY);
      onUnlocked();
    } catch (e) {
      const refusal = e instanceof EngineError ? e.code : "failed";
      set({ busy: false, refusal, ...(refusal === "totp_required" ? { codeWanted: true } : {}) });
    }
  };

  return {
    getState: () => form,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    type: (field: AccountField, value: string) => set({ [field]: value }),
    create: async () => {
      if (form.password !== form.confirm) {
        set({ refusal: "mismatch" });
        return;
      }
      await run(async () => { await vault.accountCreate(entry()); });
    },
    signIn: () => run(async () => {
      const password = form.password;
      await vault.accountSignIn(entry());
      await vault.unlock(password);
    }),
  };
}

/** `createAccountForm` for a React view. */
export function useAccountForm(sources: AccountSources) {
  const unlockedRef = useRef(sources.onUnlocked);
  useEffect(() => {
    unlockedRef.current = sources.onUnlocked;
  }, [sources.onUnlocked]);
  const [account] = useState(() => createAccountForm({ ...sources, onUnlocked: () => unlockedRef.current() }));
  const form = useSyncExternalStore(account.subscribe, account.getState);
  return { ...form, type: account.type, create: account.create, signIn: account.signIn };
}
