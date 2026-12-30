/**
 * Signing in on a device with no vault, for a person whose account is the site's: they type the master password, their own
 * browser asks them at the site, and the engine brings the vault here. The engine decides everything; the typed password
 * goes to it and is dropped when it succeeds. Refusals come out as the engine's codes; the app words them.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { EngineError } from "./engine.js";
import type { VaultClient } from "./vault.js";

export interface AccountSources {
  vault: Pick<VaultClient, "accountBrowserBegin" | "accountBrowserFinish"> & { unlock: (password: string) => Promise<unknown> };
  /** Opens an address in the person's own browser, never in a window of the app. */
  open: (page: string) => unknown;
  /** The vault is here and open. */
  onUnlocked: () => void;
}

export interface AccountForm {
  password: string;
  /** `browser`: waiting for the person at the site. They may press again, which starts over. */
  step: "form" | "browser";
  /** The engine's code. */
  refusal: string | undefined;
}

const EMPTY: AccountForm = { password: "", step: "form", refusal: undefined };

export function createAccountForm({ vault, open, onUnlocked }: AccountSources) {
  let form: AccountForm = EMPTY;
  /** Counts the starts: an older one that ends says nothing any more. */
  let latest = 0;
  const listeners = new Set<() => void>();
  const set = (patch: Partial<AccountForm>): void => {
    form = { ...form, ...patch };
    for (const listener of listeners) listener();
  };
  return {
    getState: (): AccountForm => form,
    subscribe: (listener: () => void): (() => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    type: (password: string): void => set({ password }),
    signIn: async (): Promise<void> => {
      const mine = ++latest;
      const password = form.password;
      set({ step: "browser", refusal: undefined });
      try {
        const { page } = await vault.accountBrowserBegin();
        await open(page);
        await vault.accountBrowserFinish(password);
        await vault.unlock(password);
        set(EMPTY);
        onUnlocked();
      } catch (e) {
        if (mine === latest) set({ step: "form", refusal: e instanceof EngineError ? e.code : "failed" });
      }
    },
  };
}

/** `createAccountForm` for a React view. */
export function useAccountForm(sources: AccountSources) {
  const current = useRef(sources);
  useEffect(() => {
    current.current = sources;
  }, [sources]);
  const [account] = useState(() => createAccountForm({
    vault: sources.vault,
    open: (page) => current.current.open(page),
    onUnlocked: () => current.current.onUnlocked(),
  }));
  const form = useSyncExternalStore(account.subscribe, account.getState);
  return { ...form, type: account.type, signIn: account.signIn };
}
