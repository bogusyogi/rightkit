// The pairing flow on the page: which steps wait on the other device and are polled, one read in flight at a time, and what
// follows the last step. The app owns the screens and every sentence.

import { createStore, type Observable } from "../observable.js";
import type { VaultSession } from "../session.js";
import type { EnrollClient } from "./client.js";
import type { EnrollStatus } from "./protocol.js";
import { ENROLL_LIMITS, type PairStep } from "./types.js";

const WAITING: readonly PairStep[] = ["waiting_offer", "compare", "waiting_draft", "waiting_bundle"];

/** Which form or notice the page shows. */
export type PairingScreen = "start" | "failed" | "compare" | "ready" | "waiting";

export interface PairingFields {
  readonly invitation: string;
  readonly code: string;
  readonly password: string;
  readonly secretKey: string;
}

export interface PairingState {
  readonly screen: PairingScreen;
  readonly fields: PairingFields;
  /** The fields of this screen are complete enough to submit. */
  readonly ready: boolean;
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
  readonly set: (name: keyof PairingFields, value: string) => void;
  /** Run the step this screen's fields are for, and drop what was typed once it succeeds. */
  readonly submit: () => Promise<void>;
  /** Leave the flow: drop what was typed and end the enroll worker, which discards every session. */
  readonly leave: () => void;
}

const EMPTY: PairingFields = { invitation: "", code: "", password: "", secretKey: "" };

function screenOf(step: PairStep, status: EnrollStatus | undefined): PairingScreen {
  // A failed step with nothing to report goes back to the start form.
  if (step === "idle" || (step === "failed" && !status?.pair.error)) return "start";
  if (step === "failed" || step === "compare" || step === "ready") return step;
  return "waiting";
}

function complete(screen: PairingScreen, f: PairingFields): boolean {
  if (screen === "start") return f.invitation.trim() !== "";
  if (screen === "compare") return f.code.replace(/\D/g, "").length === ENROLL_LIMITS.codeDigits;
  return screen === "ready" && f.password !== "" && f.secretKey.trim() !== "";
}

export function createPairing(options: PairingOptions): Pairing {
  const { client, session, describe } = options;
  const store = createStore<PairingState>({ screen: "start", fields: EMPTY, ready: false, status: undefined, step: "idle", busy: false, error: "" });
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
  const fill = (patch: Partial<PairingFields>): void => {
    const now = store.getState();
    const fields = { ...now.fields, ...patch };
    store.set({ fields, ready: complete(now.screen, fields) });
  };
  function show(status: EnrollStatus): void {
    const screen = screenOf(status.pair.step, status);
    store.set({ status, step: status.pair.step, screen, ready: complete(screen, store.getState().fields) });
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

  const flow: Pairing = {
    getState: store.getState,
    subscribe: store.subscribe,
    set: (name, value) => fill({ [name]: value }),
    async submit() {
      const { screen, fields, ready, busy } = store.getState();
      if (!ready || busy) return;
      if (screen === "start") {
        if (await flow.begin(fields.invitation)) fill({ invitation: "" });
      } else if (screen === "compare") {
        if (await flow.confirm(fields.code)) fill({ code: "" });
      } else if (await flow.finish(fields.password, fields.secretKey)) {
        fill({ password: "", secretKey: "" });
      }
    },
    leave() {
      fill(EMPTY);
      client.stop();
    },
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
      fill(EMPTY);
      void client.call("pair_cancel", {}).catch(() => undefined);
    },
    startOver() {
      fill(EMPTY);
      void client.call("pair_cancel", {}).then(show, () => undefined);
      store.set({ error: "" });
    },
  };
  return flow;
}
