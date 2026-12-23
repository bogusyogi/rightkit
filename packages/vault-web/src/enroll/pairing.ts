// The pairing flow on the page: which steps wait on the other device and are polled, one read in flight at a time, and what
// follows the last step. The app owns the screens and every sentence.

import { createStore, type Observable } from "../observable.js";
import type { VaultSession } from "../session.js";
import type { EnrollClient } from "./client.js";
import type { EnrollStatus } from "./protocol.js";
import { ENROLL_LIMITS, type PairStep } from "./types.js";

const WAITING: readonly PairStep[] = ["waiting_offer", "compare", "waiting_draft", "waiting_bundle"];

export interface PairingState {
  readonly status: EnrollStatus | undefined;
  readonly step: PairStep;
  readonly busy: boolean;
  readonly error: string;
}

export interface PairingOptions {
  readonly client: Pick<EnrollClient, "call" | "stop">;
  readonly session: Pick<VaultSession, "call" | "opened">;
  /** The app's wording for a failure. */
  readonly describe: (error: unknown) => string;
  readonly pollMs?: number;
  /** Defaults to reloading the page. */
  readonly reload?: () => void;
}

/** The steps a person drives resolve true on success, so the caller can drop what was typed. */
export interface Pairing extends Observable<PairingState> {
  /** Poll while a step waits on the other device. Returns the function that stops polling. */
  readonly watch: () => () => void;
  readonly begin: (invitation: string) => Promise<boolean>;
  readonly confirm: (typed: string) => Promise<boolean>;
  /** Write the joined vault, open it, and end the enroll worker. */
  readonly finish: (password: string, secretKey: string) => Promise<boolean>;
  readonly cancel: () => void;
  readonly startOver: () => void;
}

export function createPairing(options: PairingOptions): Pairing {
  const { client, session, describe } = options;
  const store = createStore<PairingState>({ status: undefined, step: "idle", busy: false, error: "" });
  let watching = false;
  let polling = false;
  let timer: ReturnType<typeof setInterval> | undefined;

  const poll = (): void => {
    if (polling) return;
    polling = true;
    client.call("pair_poll", {})
      .then(show, (e: unknown) => store.set({ error: describe(e) }))
      .finally(() => { polling = false; });
  };
  const schedule = (): void => {
    const wanted = watching && WAITING.includes(store.getState().step);
    if (wanted && timer === undefined) timer = setInterval(poll, options.pollMs ?? ENROLL_LIMITS.pollMs);
    if (!wanted && timer !== undefined) {
      clearInterval(timer);
      timer = undefined;
    }
  };
  function show(status: EnrollStatus): void {
    store.set({ status, step: status.pair.step });
    schedule();
  }

  const guard = async (work: () => Promise<void>): Promise<boolean> => {
    if (store.getState().busy) return false;
    store.set({ error: "", busy: true });
    try {
      await work();
      return true;
    } catch (e) {
      store.set({ error: describe(e) });
      return false;
    } finally {
      store.set({ busy: false });
    }
  };

  // After the worker wrote the joined vault: open it in the vault worker with the same password and Secret Key.
  const open = async (password: string, secretKey: string): Promise<void> => {
    try {
      const status = await session.call("unlock", { password, secretKey: secretKey.trim() });
      session.opened(status.account);
    } catch {
      // The vault was written and is complete. Whatever stopped the unlock (memory, storage), a reload lands on the
      // normal unlock screen for it. No pairing state is needed any more.
      client.stop();
      if (options.reload) options.reload();
      else window.location.reload();
    }
  };

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    watch() {
      watching = true;
      schedule();
      return () => {
        watching = false;
        schedule();
      };
    },
    begin: (invitation) => guard(async () => { show(await client.call("pair_start", { invitation })); }),
    confirm: (typed) => guard(async () => { show(await client.call("pair_confirm", { typed })); }),
    finish: (password, secretKey) =>
      guard(async () => {
        try {
          await client.call("pair_finish", { password, secretKey });
        } catch (error) {
          // The worker may have ended the session; read its step so the start-over screen shows.
          await client.call("status", {}).then(show, () => undefined);
          throw error;
        }
        await open(password, secretKey);
        client.stop();
      }),
    cancel() {
      void client.call("pair_cancel", {}).catch(() => undefined);
    },
    startOver() {
      void client.call("pair_cancel", {}).then(show, () => undefined);
      store.set({ error: "" });
    },
  };
}
