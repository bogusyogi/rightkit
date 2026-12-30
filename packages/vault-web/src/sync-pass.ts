// One sync pass on demand, and what its answer means. The order is the rule: the roster the pass verified is checked
// first, so a revocation in it wipes before anything else is read from the answer. The app owns the wording.

import type { Revocation } from "./enroll/revocation.js";
import { createStore, type Observable } from "./observable.js";
import type { CommandMap } from "./protocol.js";
import type { VaultSession } from "./session.js";
import { syncRefusal } from "./types.js";

export type SyncOutcome =
  /** This device is revoked, by the signed roster or the core's `self_revoked`. The vault is locked. */
  | "revoked"
  /** The server's answer contradicts the signed roster and was discarded. */
  | "contradicted"
  /** The server refused this device's sign-in. The vault is locked and nothing was wiped on that word. */
  | "sign_in_refused"
  /** The pass finished and its roster was checked, or it carried none. */
  | "done"
  | "rollback"
  /** No answer, an unfinished pass, or a roster that could not be checked. */
  | "failed";

export interface SyncPassSteps {
  /** The `sync.pass` worker call. Its errors are passed on. */
  pass(): Promise<CommandMap["sync.pass"]["result"]>;
  readonly revocation: Pick<Revocation, "reconcilePass" | "serverSaysRevoked">;
  /** Lock the session. */
  lock(why: "revoked" | "sign_in_refused"): void;
}

export async function runSyncPass(steps: SyncPassSteps): Promise<SyncOutcome> {
  const { status, serverRefused, roster } = await steps.pass();
  const checked = await steps.revocation.reconcilePass(roster, () => steps.lock("revoked"));
  if (checked === "revoked") return "revoked";
  const refusal = syncRefusal({ status, serverRefused });
  if (refusal === "self_revoked") {
    steps.lock("revoked");
    return "revoked";
  }
  if (refusal === "server_contradicts_roster") return "contradicted";
  if (refusal === "auth") {
    // A refused pass verifies no roster, so there is none to re-read and this ends "unverified".
    await steps.revocation.serverSaysRevoked(
      () => Promise.reject(new Error("roster unavailable")),
      () => steps.lock("sign_in_refused"),
    );
    return "sign_in_refused";
  }
  if (status["code"] === "ok" && checked !== "unverified") return "done";
  return status["code"] === "rollback" ? "rollback" : "failed";
}

export interface SyncPassState {
  readonly busy: boolean;
  /** What the last pass meant. Undefined while one runs, before the first, and after one that threw. */
  readonly outcome: SyncOutcome | undefined;
  /** A revoked device still holds the root key: its replacement waits for the master password. */
  readonly rotationOwed: boolean;
  /** The wording for a pass that threw, else empty. */
  readonly error: string;
}

export type SyncPassOptions = Pick<SyncPassSteps, "revocation" | "lock"> & {
  /** The app's wording for a failure of the worker. */
  readonly describe: (error: unknown) => string;
} & (
  /** The session's `call`: the pass is its `sync.pass` command. */
  | { readonly call: VaultSession["call"] }
  | Pick<SyncPassSteps, "pass">
);

export interface SyncPass extends Observable<SyncPassState> {
  /** One pass. A second call while one runs does nothing. */
  readonly run: () => Promise<void>;
}

function passOf(source: { readonly call: VaultSession["call"] } | Pick<SyncPassSteps, "pass">): SyncPassSteps["pass"] {
  if ("call" in source) {
    const { call } = source;
    return () => call("sync.pass", {});
  }
  const { pass } = source;
  return () => pass();
}

export function createSyncPass(options: SyncPassOptions): SyncPass {
  const store = createStore<SyncPassState>({ busy: false, outcome: undefined, rotationOwed: false, error: "" });
  const steps: SyncPassSteps = {
    revocation: options.revocation,
    lock: (why) => options.lock(why),
    pass: async () => {
      const result = await passOf(options)();
      store.set({ rotationOwed: result.status["root_rotation_owed"] === true });
      return result;
    },
  };
  return {
    getState: store.getState,
    subscribe: store.subscribe,
    async run() {
      if (store.getState().busy) return;
      store.set({ busy: true, outcome: undefined, error: "" });
      try {
        store.set({ outcome: await runSyncPass(steps) });
      } catch (e) {
        store.set({ error: options.describe(e) });
      } finally {
        store.set({ busy: false });
      }
    },
  };
}
