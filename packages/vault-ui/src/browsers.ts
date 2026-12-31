/**
 * The browsers the extension can reach this app from, as the engine serves them (`browser.*`). The client names the calls
 * and their shapes only; no vault data passes through them.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the browser client. */
export type BrowserCommand =
  | "browser.install" | "browser.remove" | "browser.status"
  | "vault.browser.pairings" | "vault.browser.pair_decide" | "vault.browser.unpair"
  | "vault.browser.never_list" | "vault.browser.never_remove";

/** A browser's extension by its pairing key. `code` is the six digits its pop-up shows. */
export interface PairingRequest {
  key: string;
  code: string;
}

export interface PairedBrowser extends PairingRequest {
  paired_at: number;
}

export interface Pairings {
  paired: PairedBrowser[];
  pending: PairingRequest[];
}

export interface Browser {
  browser: string;
  /** `written` and `removed` answer a change; the others say how things stand. `foreign`: another program's entry, left alone. */
  state: "written" | "removed" | "present" | "absent" | "foreign" | "failed" | "skipped" | "not_bundled";
}

export type BrowserState = Browser["state"];

export function createBrowserClient(call: EngineCall<BrowserCommand>) {
  const list = async (cmd: BrowserCommand): Promise<Browser[]> => (await call<{ browsers: Browser[] }>(cmd)).browsers;
  return {
    status: () => list("browser.status"),
    install: () => list("browser.install"),
    remove: () => list("browser.remove"),
    pairings: () => call<Pairings>("vault.browser.pairings"),
    decide: async (key: string, approve: boolean): Promise<void> => void (await call("vault.browser.pair_decide", { key, approve })),
    unpair: async (key: string): Promise<void> => void (await call("vault.browser.unpair", { key })),
    /** The sites "never for this site" was chosen on. */
    neverSites: async (): Promise<string[]> => (await call<{ origins: string[] }>("vault.browser.never_list")).origins,
    /** Saving is offered on the site again. */
    allowSite: async (origin: string): Promise<void> => void (await call("vault.browser.never_remove", { origin })),
  };
}

export type BrowserClient = ReturnType<typeof createBrowserClient>;
