/**
 * The browsers the extension can reach this app from, as the engine serves them (`browser.*`). The client names the calls
 * and their shapes only; no vault data passes through them.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the browser client. */
export type BrowserCommand = "browser.install" | "browser.remove" | "browser.status";

/** `written` and `removed` answer a change; the others say how things stand. `foreign`: another program's entry, left alone. */
export type BrowserState = "written" | "removed" | "present" | "absent" | "foreign" | "failed" | "skipped" | "not_bundled";

export interface Browser {
  browser: string;
  state: BrowserState;
}

export function createBrowserClient(call: EngineCall<BrowserCommand>) {
  const list = async (cmd: BrowserCommand): Promise<Browser[]> => (await call<{ browsers: Browser[] }>(cmd)).browsers;
  return {
    status: () => list("browser.status"),
    install: () => list("browser.install"),
    remove: () => list("browser.remove"),
  };
}

export type BrowserClient = ReturnType<typeof createBrowserClient>;
