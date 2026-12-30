/**
 * Getting into Ward on a device with no vault. The person's own browser comes first: they sign in at the site, or make an
 * account and a vault there. Then they type the master password, and the engine brings the vault here. The engine decides
 * everything; the typed password goes to it and is dropped when it succeeds. Refusals come out as the engine's codes; the
 * app words them.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { EngineError } from "./engine.js";
import type { VaultClient } from "./vault.js";

export interface AccountSources {
  vault: Pick<VaultClient, "accountBrowserBegin" | "accountBrowserFinish" | "accountBrowserOpen" | "accountBrowserCancel"> & { unlock: (password: string) => Promise<unknown> };
  /** Opens an address in the person's own browser, never in a window of the app. */
  open: (page: string) => unknown;
  /** A vault is here: read its state again. It is open, unless the engine could not open it after bringing it. */
  onUnlocked: () => void;
}

export interface AccountForm {
  password: string;
  /** `browser`: waiting for the person at the site; they may start again. `opening`: the master password is being tried. */
  step: "start" | "browser" | "password" | "opening";
  /** The engine's code. */
  refusal: string | undefined;
}

const START: AccountForm = { password: "", step: "start", refusal: undefined };
const codeOf = (e: unknown): string => (e instanceof EngineError ? e.code : "failed");

export function createAccountForm({ vault, open, onUnlocked }: AccountSources) {
  let form: AccountForm = START;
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
    type: (password: string): void => set({ password, refusal: undefined }),
    /** Opens the browser and waits for the person to come back signed in. */
    start: async (isNew = false): Promise<void> => {
      const mine = ++latest;
      set({ ...START, step: "browser" });
      try {
        const { page } = await vault.accountBrowserBegin(isNew);
        if (mine !== latest) return;
        await open(page);
        await vault.accountBrowserFinish();
        if (mine === latest) set({ step: "password" });
      } catch (e) {
        if (mine === latest) set({ ...START, refusal: codeOf(e) });
      }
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
        // Something else brought a vault meanwhile: its own screen comes next.
        if (refusal === "exists") {
          set(START);
          onUnlocked();
          return;
        }
        // The site's sign-in ran out: only the browser helps. Anything else is another try here.
        set(refusal === "signed_out" ? { ...START, refusal } : { password: "", step: "password", refusal });
        return;
      }
      // The vault is here now. If it does not open, the locked screen is the way on, not this form.
      await vault.unlock(password).catch(() => undefined);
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
  return { ...form, type: account.type, start: account.start, cancel: account.cancel, open: account.open };
}
