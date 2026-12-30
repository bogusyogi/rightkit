/**
 * Getting into Ward through the site. The person's own browser comes first: they sign in there, or make an account and a
 * vault. Then they type the master password, and the engine does the rest. On a device with no vault it brings the vault
 * here. On the lock screen, for a forgotten master password, the person resets it at the site (`resetPassword`), says they
 * have a new one (`haveNewPassword`), and the vault here takes it and opens. The engine decides everything; the typed
 * password goes to it and is dropped when it succeeds. Refusals come out as the engine's codes; the app words them.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { EngineError } from "./engine.js";
import type { VaultClient } from "./vault.js";

export interface AccountSources {
  vault: Pick<VaultClient, "accountBrowserBegin" | "accountBrowserFinish" | "accountBrowserOpen" | "accountBrowserCancel" | "accountResetPage"> & { unlock: (password: string) => Promise<unknown> };
  /** Opens an address in the person's own browser, never in a window of the app. */
  open: (page: string) => unknown;
  /** A vault is here: read its state again. It is open, unless the engine could not open it after bringing it. */
  onUnlocked: () => void;
}

export interface AccountForm {
  password: string;
  /**
   * `reset`: the site's reset page is open, and the person says when they have a new password. `browser`: waiting for the
   * person at the site; they may start again. `opening`: the master password is being tried.
   */
  step: "start" | "reset" | "browser" | "password" | "opening";
  /** The engine's code. */
  refusal: string | undefined;
}

const START: AccountForm = { password: "", step: "start", refusal: undefined };
const RESET: AccountForm = { ...START, step: "reset" };
const codeOf = (e: unknown): string => (e instanceof EngineError ? e.code : "failed");

export function createAccountForm({ vault, open, onUnlocked }: AccountSources) {
  let form: AccountForm = START;
  /** Counts the starts: an older one that ends says nothing any more. */
  let latest = 0;
  /** The sign-in under way is for a forgotten password, on the vault that is already here. */
  let forgotten = false;
  const listeners = new Set<() => void>();
  const set = (patch: Partial<AccountForm>): void => {
    form = { ...form, ...patch };
    for (const listener of listeners) listener();
  };
  /** Where a sign-in that has to be done again starts over. */
  const again = (): AccountForm => (forgotten ? RESET : START);
  const signIn = async (isNew: boolean): Promise<void> => {
    const mine = ++latest;
    set({ ...START, step: "browser" });
    try {
      const { page } = await vault.accountBrowserBegin(isNew, forgotten);
      if (mine !== latest) return;
      await open(page);
      await vault.accountBrowserFinish();
      if (mine === latest) set({ step: "password" });
    } catch (e) {
      if (mine === latest) set({ ...again(), refusal: codeOf(e) });
    }
  };
  return {
    getState: (): AccountForm => form,
    subscribe: (listener: () => void): (() => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    type: (password: string): void => set({ password, refusal: undefined }),
    /** Opens the browser and waits for the person to come back signed in. */
    start: (isNew = false): Promise<void> => {
      forgotten = false;
      return signIn(isNew);
    },
    /** A forgotten master password: opens the page where it is reset. */
    resetPassword: async (): Promise<void> => {
      // A sign-in still waiting for the browser, or an open under way, is left.
      if (form.step !== "start" && form.step !== "reset") void vault.accountBrowserCancel().catch(() => undefined);
      const mine = ++latest;
      forgotten = true;
      set(RESET);
      try {
        const { page } = await vault.accountResetPage();
        if (mine === latest) await open(page);
      } catch (e) {
        if (mine === latest) set({ refusal: codeOf(e) });
      }
    },
    /** The password was reset at the site: sign in there, then type the new one. */
    haveNewPassword: (): Promise<void> => {
      forgotten = true;
      return signIn(false);
    },
    /** Back to the start; a browser that comes back later changes nothing. */
    cancel: (): void => {
      latest += 1;
      set(START);
      void vault.accountBrowserCancel().catch(() => undefined);
    },
    open: async (): Promise<void> => {
      if (form.step !== "password" || form.password === "") return;
      const { password } = form;
      const mine = ++latest;
      set({ step: "opening", refusal: undefined });
      try {
        await vault.accountBrowserOpen(password);
      } catch (e) {
        if (mine !== latest) return;
        const refusal = codeOf(e);
        // Something else brought a vault, or opened it, meanwhile: its own screen comes next.
        if (refusal === (forgotten ? "unlocked" : "exists")) {
          set(START);
          onUnlocked();
          return;
        }
        // The site's sign-in ran out: only the browser helps. Anything else is another try here.
        set(refusal === "signed_out" ? { ...again(), refusal } : { password: "", step: "password", refusal });
        return;
      }
      // Left while it was being opened: this says nothing any more.
      if (mine !== latest) return;
      // The vault is here now. If it does not open, the locked screen is the way on, not this form. After a forgotten
      // password the engine has already unlocked it.
      if (!forgotten) await vault.unlock(password).catch(() => undefined);
      if (mine !== latest) return;
      set(START);
      onUnlocked();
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
  const { type, start, resetPassword, haveNewPassword, cancel, open } = account;
  return { ...form, type, start, resetPassword, haveNewPassword, cancel, open };
}
