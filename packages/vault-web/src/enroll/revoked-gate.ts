// The gate in front of a revoked browser: whether this browser carries a revocation marker, and the one thing offered when
// it does. The status read also finishes an erase that a crash interrupted. If it cannot be read the gate stays open; the
// vault worker still refuses to unlock a vault whose ciphertext is gone. The app owns the screen.
import { createStore, type Observable } from "../observable.js";
import type { EnrollClient } from "./client.js";
import type { Revocation } from "./revocation.js";

export interface RevokedGateState {
  readonly revoked: boolean;
  readonly busy: boolean;
}

export interface RevokedGateOptions {
  readonly client: Pick<EnrollClient, "call" | "stop">;
  readonly revocation: Pick<Revocation, "onRevoked">;
  /** Defaults to reloading the page. */
  readonly reload?: () => void;
}

export interface RevokedGate extends Observable<RevokedGateState> {
  /** Read the status and follow later revocations. Returns the stop. */
  readonly watch: () => () => void;
  /** Re-read the revocation marker (for example after another tab broadcast a lock). */
  readonly recheck: () => void;
  /** Acknowledge the erase, end the enroll worker and reload. */
  readonly setUpAgain: () => Promise<void>;
}

export function createRevokedGate(options: RevokedGateOptions): RevokedGate {
  const { client } = options;
  const store = createStore<RevokedGateState>({ revoked: false, busy: false });
  let live = false;
  const check = (): void => {
    client.call("status", {}).then((s) => { if (live && s.revoked) store.set({ revoked: true }); }, () => undefined);
  };
  return {
    getState: store.getState,
    subscribe: store.subscribe,
    watch() {
      live = true;
      check();
      const off = options.revocation.onRevoked(() => store.set({ revoked: true }));
      return () => {
        live = false;
        off();
      };
    },
    recheck() {
      if (live && !store.getState().revoked) check();
    },
    async setUpAgain() {
      if (store.getState().busy) return;
      store.set({ busy: true });
      try {
        await client.call("ack_revoked", {});
      } catch {
        store.set({ busy: false });
        return;
      }
      client.stop();
      if (options.reload) options.reload();
      else window.location.reload();
    },
  };
}
