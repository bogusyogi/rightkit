// The two stage machines of a recovery on the page, above `RecoveryAttempt` and `finishRecovery`: which worker call each
// stage makes, when the attempt is forgotten, when secrets are dropped, and that `recovery.saved` follows only the person's
// confirmation. The app owns the screens and every sentence.

import { VaultCallError } from "../client.js";
import { createStore, type Observable } from "../observable.js";
import type { VaultSession } from "../session.js";
import type { EnrollClient } from "./client.js";
import { RecoveryAttempt, finishRecovery } from "./recovery.js";

export type RecoveryStage = "signin" | "verify" | "unlock" | "finish";

export interface RecoveryFields {
  readonly account: string;
  readonly code: string;
  readonly anchor: string;
  readonly generation: string;
  readonly password: string;
  readonly secretKey: string;
}

export interface RecoveryState {
  readonly stage: RecoveryStage;
  readonly fields: RecoveryFields;
  /** The fields of this stage are complete enough to submit. */
  readonly ready: boolean;
  readonly busy: boolean;
  readonly error: string;
}

export interface RecoveryOptions {
  readonly session: Pick<VaultSession, "call" | "hold" | "resumed">;
  readonly client: Pick<EnrollClient, "call" | "stop">;
  /** The app's wording for a failure of either worker. */
  readonly describe: (error: unknown) => string;
}

export interface Recovery extends Observable<RecoveryState> {
  readonly set: (name: keyof RecoveryFields, value: string) => void;
  /** Sign in with the recovery code. */
  readonly signIn: () => Promise<void>;
  /** Fetch the recovery bundle. */
  readonly verify: () => Promise<void>;
  /** Prepare the new device, send it and unlock. */
  readonly prepare: () => Promise<void>;
  /** The recovery is finished and the new code saved: end the enroll worker and open the vault. */
  readonly finished: () => void;
  readonly cancel: () => void;
  /** Leave the flow: forget the attempt and every field, and end the enroll worker. */
  readonly leave: () => void;
}

const EMPTY: RecoveryFields = { account: "", code: "", anchor: "", generation: "", password: "", secretKey: "" };

function ready(stage: RecoveryStage, f: RecoveryFields): boolean {
  if (stage === "signin") return f.account.trim() !== "" && f.code.trim() !== "";
  if (stage === "verify") return f.anchor.trim() !== "" && /^\d{1,9}$/.test(f.generation.trim());
  return stage === "unlock" && f.password !== "" && f.secretKey.trim() !== "";
}

export function createRecovery(options: RecoveryOptions): Recovery {
  const { session, client } = options;
  const store = createStore<RecoveryState>({ stage: "signin", fields: EMPTY, ready: false, busy: false, error: "" });
  // One entry is prepared per attempt; a retry after a failed send or unlock reuses it (see RecoveryAttempt).
  const attempt = new RecoveryAttempt();
  let bundle = "";

  const show = (stage: RecoveryStage, fields: RecoveryFields): void => {
    store.set({ stage, fields, ready: ready(stage, fields) });
  };

  const guard = async (stage: RecoveryStage, work: (fields: RecoveryFields) => Promise<void>): Promise<void> => {
    const now = store.getState();
    if (now.busy || now.stage !== stage || !now.ready) return;
    store.set({ error: "", busy: true });
    try {
      await work(now.fields);
    } catch (e) {
      store.set({ error: options.describe(e) });
    } finally {
      store.set({ busy: false });
    }
  };

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    set(name, value) {
      // The prepared entry was made from the old password and Secret Key.
      if (name === "password" || name === "secretKey") attempt.forget();
      show(store.getState().stage, { ...store.getState().fields, [name]: value });
    },
    signIn: () =>
      guard("signin", async (f) => {
        await client.call("recover_code", { account: f.account.trim(), code: f.code.trim() });
        show("verify", store.getState().fields);
      }),
    verify: () =>
      guard("verify", async () => {
        bundle = (await client.call("recover_bundle", {})).bundle;
        show("unlock", store.getState().fields);
      }),
    prepare: () =>
      guard("unlock", async (f) => {
        const kit = f.secretKey.trim();
        const status = await attempt.run({
          prepare: () =>
            session.call("recovery.prepare", {
              account: f.account.trim(),
              code: f.code.trim(),
              bundle,
              anchor: f.anchor.trim(),
              kitGeneration: Number.parseInt(f.generation, 10),
              password: f.password,
              kit,
            }),
          send: async (entry) => {
            await client.call("recover_send", {
              entryJson: entry.entryJson,
              statementJson: entry.statementJson,
              newVerifier: entry.newVerifier,
            });
          },
          unlock: () => session.call("unlock", { password: f.password, secretKey: kit }),
        });
        // Unlocked from here on, so the automatic locks must apply. A lock leaves the recovery to be resumed after an unlock.
        session.hold(status.account);
        bundle = "";
        show("finish", { ...store.getState().fields, code: "", password: "", secretKey: "" });
      }),
    finished() {
      if (store.getState().stage !== "finish") return;
      attempt.forget();
      client.stop();
      session.resumed();
    },
    cancel() {
      attempt.forget();
      bundle = "";
      show(store.getState().stage, EMPTY);
      void client.call("recover_cancel", {}).catch(() => undefined);
    },
    leave() {
      attempt.forget();
      bundle = "";
      show(store.getState().stage, EMPTY);
      client.stop();
    },
  };
}

export type RecoveryFinishStage = "working" | "missing" | "newcode";

export interface RecoveryFinishState {
  readonly stage: RecoveryFinishStage;
  readonly busy: boolean;
  readonly error: string;
  readonly missingKeys: number;
  readonly newCode: string;
}

export interface RecoveryFinishingOptions {
  readonly session: Pick<VaultSession, "call">;
  readonly describe: (error: unknown) => string;
  /** The wording for a run that never reported finished. */
  readonly exhaustedMessage: string;
  /** Called once `recovery.saved` has succeeded. */
  readonly onSaved: () => void;
}

export interface RecoveryFinishing extends Observable<RecoveryFinishState> {
  /** The first run. Later calls do nothing: two runs at once would contend for the sync step. */
  readonly start: () => Promise<void>;
  readonly retry: () => Promise<void>;
  /** For a person with no other device: go on without the items that cannot be opened. */
  readonly continueWithMissing: () => Promise<void>;
  /** The person says the new code is saved. */
  readonly saved: () => Promise<void>;
}

export function createRecoveryFinishing(options: RecoveryFinishingOptions): RecoveryFinishing {
  const { session } = options;
  // Starts busy: the first run begins at once, so no retry control shows before it.
  const store = createStore<RecoveryFinishState>({ stage: "working", busy: true, error: "", missingKeys: 0, newCode: "" });
  let started = false;
  let running = false;
  let accept = false;

  const guard = async (work: () => Promise<void>): Promise<void> => {
    if (running) return;
    running = true;
    store.set({ error: "", busy: true });
    try {
      await work();
    } catch (e) {
      store.set({ error: options.describe(e) });
    } finally {
      running = false;
      store.set({ busy: false });
    }
  };

  const finish = async (): Promise<void> => {
    const outcome = await finishRecovery((acceptMissing) => session.call("recovery.finish", { acceptMissing }), accept);
    if (outcome.kind === "missing") store.set({ stage: "missing", missingKeys: outcome.missingKeys });
    else if (outcome.kind === "newcode") store.set({ stage: "newcode", newCode: outcome.newCode });
    else throw new VaultCallError("sync", options.exhaustedMessage);
  };

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    start() {
      if (started) return Promise.resolve();
      started = true;
      return guard(finish);
    },
    retry: () => guard(finish),
    continueWithMissing: () =>
      guard(async () => {
        accept = true;
        await finish();
      }),
    saved() {
      if (store.getState().newCode === "") return Promise.resolve();
      return guard(async () => {
        await session.call("recovery.saved", {});
        store.set({ newCode: "" });
        options.onSaved();
      });
    },
  };
}
