// The enrollment worker. It owns the roster revocation check and the passkey (PRF) record of a browser that already holds a
// vault. Keys stay in wasm memory (wasm.ts). Termination of this worker discards every session.
//
// Safety rules enforced here and again in the core:
//  - Revocation is believed only from the signed roster. A server saying "revoked" causes a re-read, never a wipe.
//  - A passkey record is made only from a vault just opened with the master password, and stored only after two ceremonies.
import { CiphertextStore, type StoreBackend } from "../store.js";
import type { PersistedVault } from "../types.js";
import { type EnrollCopy, EnrollError } from "./errors.js";
import { type EnrollDatabase, EnrollStoreError, EnrollStore, finishRevocationWipe, withEnrollStore } from "./store.js";
import { ENROLL_LIMITS, type DeviceRecord, type RosterPin } from "./types.js";
import type { EnrollCommandMap, EnrollCommandName, EnrollReply, EnrollRequest, EnrollStatus, PrfCreateOptions } from "./protocol.js";
import type { EnrollWasm, PrfEnrollmentSteps } from "./wasm.js";

/** The part of a dedicated worker's global scope this file uses. */
export interface EnrollWorkerScope {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (event: MessageEvent<unknown>) => void): void;
}

export interface EnrollWorkerDeps {
  readonly scope: EnrollWorkerScope;
  /** The enrollment wasm operations, bound to the app's loader (`bindEnrollWasm`). */
  readonly wasm: EnrollWasm;
  /** Opens the vault's ciphertext store. Called once, on first use. */
  readonly openVaultBackend: () => Promise<StoreBackend>;
  /** The database that keeps this browser's passkey record and revocation marker. */
  readonly enrollDatabase: EnrollDatabase;
  /** The passkey's relying-party name, and the label that starts the passkey's user name. */
  readonly passkey: { readonly rpName: string; readonly userLabel: string };
  /** The wording the app shows. */
  readonly copy: EnrollCopy;
}

const nowSeconds = () => Math.floor(Date.now() / 1000);

/** Start serving enrollment commands. Posts `{ enrollReady: true }` once every handler is installed. */
export function startEnrollWorker(deps: EnrollWorkerDeps): void {
  const { scope, wasm, copy } = deps;
  // The passkey enrolment is the core's (`prf_enroll.rs`). It and this timer are memory only and die with the worker.
  let prf: PrfEnrollmentSteps | undefined;
  let prfTimer: ReturnType<typeof setTimeout> | undefined;

  // The vault package's store, opened once per worker and reused by every command. A failed open is not kept, so the next
  // call retries.
  let vaultStore: Promise<CiphertextStore> | undefined;
  function packageStore(): Promise<CiphertextStore> {
    vaultStore ??= deps.openVaultBackend().then(
      (backend) => new CiphertextStore(backend),
      (error: unknown) => { vaultStore = undefined; throw error; },
    );
    return vaultStore;
  }

  const withEnroll = <T>(work: (store: EnrollStore) => Promise<T>): Promise<T> => withEnrollStore(deps.enrollDatabase, work);

  /** Whether this browser holds a vault header, read from the vault package's own store. */
  async function holdsVault(): Promise<boolean> {
    const vault = await packageStore();
    return (await vault.readMeta()) !== undefined;
  }

  function resetPrf(): void {
    if (prfTimer !== undefined) clearTimeout(prfTimer);
    prfTimer = undefined;
    prf?.reset();
  }

  // Commands run one at a time.
  let chain: Promise<unknown> = Promise.resolve();
  const serial = <T>(work: () => Promise<T>): Promise<T> => {
    const next = chain.then(work, work);
    chain = next.catch(() => undefined);
    return next;
  };

  async function status(): Promise<EnrollStatus> {
    // An interrupted revocation wipe is completed before anything is reported.
    const marker = await withEnroll(async (s) => (await s.readRevoked()) !== undefined);
    if (marker) await finishRevocationWipe(deps.enrollDatabase, await packageStore());
    const [device, record] = await withEnroll(async (s) => [await s.readDevice(), await s.readPrf()] as const);
    // A revoked browser reports so without reading the vault store, so a failure to read it can never hide the marker.
    const hasVault = marker ? false : await holdsVault();
    return {
      revoked: marker,
      hasVault,
      enrolled: device !== undefined,
      prf: record ? { present: true, credentialId: record.credentialId, prfSalt: record.prfSalt } : { present: false },
    };
  }

  // -------------------------------------------------------------------------------------------------------------
  // Roster, lock and revoke
  // -------------------------------------------------------------------------------------------------------------

  /**
   * Whose revocation a roster is checked for: a device record, or else the header and the sync pin sign-up wrote. Only a
   * record's pin advances here; the sync core keeps its own state.
   */
  async function rosterSubject(): Promise<{ account: string; deviceId: string; pin: RosterPin; record?: DeviceRecord } | undefined> {
    const record = await withEnroll((s) => s.readDevice());
    const vault = await packageStore();
    const meta = await vault.readMeta();
    // The header names the device in use. A record that names another was left by a join that stopped before its header
    // was written, and judging this vault by it could wipe it for that old device's revocation.
    if (record && (!meta || (meta.vaultId === record.account && meta.deviceId === record.deviceId))) {
      return { account: record.account, deviceId: record.deviceId, pin: record.pin, record };
    }
    const { pin } = await vault.readSync();
    return meta && pin ? { account: meta.vaultId, deviceId: meta.deviceId, pin } : undefined;
  }

  async function reconcileRoster({ entriesJson }: { entriesJson: string }): Promise<EnrollCommandMap["reconcile_roster"]["result"]> {
    if (entriesJson.length > ENROLL_LIMITS.relayBodyChars * 4) throw new EnrollError("invalid");
    const device = await rosterSubject();
    if (!device) return { state: "not_enrolled" };
    const verdict = await wasm.verifyRoster(device.pin, entriesJson, device.deviceId);
    if (verdict.state === "revoked") {
      // Marker first and alone, then the erase, so a crash anywhere still ends in a browser that will not unlock.
      await withEnroll((s) => s.markRevoked({ at: nowSeconds(), rosterSeq: verdict.rosterSeq, rosterHash: verdict.rosterHash, account: device.account, deviceId: device.deviceId }));
      resetPrf();
      await finishRevocationWipe(deps.enrollDatabase, await packageStore());
      return { state: "revoked", rosterSeq: verdict.rosterSeq };
    }
    if (verdict.state === "absent") {
      // A device that enrolled is in the signed roster. If the server's roster lacks it, the roster is not to be believed.
      // Nothing is wiped on that: a hostile server must not be able to erase a vault by omission.
      throw new EnrollError("roster_invalid");
    }
    const pin: RosterPin = { rootDevice: device.pin.rootDevice, rosterSeq: verdict.rosterSeq, rosterHash: verdict.rosterHash, generation: verdict.generation };
    const { record } = device;
    if (record) await withEnroll((s) => s.putDevice({ ...record, pin }));
    return { state: "active", rosterSeq: verdict.rosterSeq };
  }

  async function ackRevoked(): Promise<EnrollStatus> {
    await finishRevocationWipe(deps.enrollDatabase, await packageStore());
    await withEnroll((s) => s.clearRevoked());
    return status();
  }

  // -------------------------------------------------------------------------------------------------------------
  // Passkey (WebAuthn PRF) remembered browser
  // -------------------------------------------------------------------------------------------------------------

  async function prfBegin({ password }: { password: string }): Promise<PrfCreateOptions> {
    resetPrf();
    const vault = await packageStore();
    const persisted: PersistedVault | undefined = await vault.readVault();
    if (!persisted) throw new EnrollError("invalid", copy.noVault);
    const device = await withEnroll((s) => s.readDevice());
    const { deviceKeys: syncDeviceKeys } = await vault.readSync();
    prf ??= await wasm.prfEnrollment();
    const options = prf.begin({ persisted, password, device, syncDeviceKeys, rpName: deps.passkey.rpName, userLabel: deps.passkey.userLabel }, Date.now());
    // Drops the held keys when the core's window ends, even if no further step arrives.
    prfTimer = setTimeout(resetPrf, prf.remainingMs(Date.now()));
    return options;
  }

  /** The enrolment under way. The core decides whether the step asked of it is allowed. */
  function underWay(): PrfEnrollmentSteps {
    if (!prf) throw new EnrollError("expired");
    return prf;
  }

  async function prfRegister({ credentialId, output }: { credentialId: string; output: Uint8Array }): Promise<{ verifyChallenge: string }> {
    try {
      return underWay().register(credentialId, output, Date.now());
    } catch (error) {
      resetPrf();
      throw error;
    } finally {
      output.fill(0);
    }
  }

  async function prfVerify({ output }: { output: Uint8Array }): Promise<{ enabled: true }> {
    try {
      const record = underWay().verify(output, Date.now());
      await withEnroll((s) => s.putPrf(record));
      return { enabled: true };
    } finally {
      resetPrf(); // nothing is stored on any failure; the record exists only after both proofs
      output.fill(0);
    }
  }

  async function prfRemove(): Promise<EnrollStatus> {
    resetPrf();
    await withEnroll((s) => s.deletePrf());
    return status();
  }

  // -------------------------------------------------------------------------------------------------------------
  // Dispatch
  // -------------------------------------------------------------------------------------------------------------

  type Handlers = { [C in EnrollCommandName]: (params: EnrollCommandMap[C]["params"]) => Promise<EnrollCommandMap[C]["result"]> };

  const handlers: Handlers = {
    status,
    reconcile_roster: reconcileRoster,
    ack_revoked: ackRevoked,
    prf_begin: prfBegin,
    prf_register: prfRegister,
    prf_verify: prfVerify,
    prf_abort: async () => { resetPrf(); return status(); },
    prf_remove: prfRemove,
  };

  function describe(error: unknown): { code: string; message: string } {
    if (error instanceof EnrollError) return { code: error.code, message: error.text ?? copy.codes[error.code] };
    if (error instanceof EnrollStoreError) {
      return error.code === "blocked"
        ? { code: "blocked", message: copy.storageBlocked }
        : { code: "unavailable", message: copy.storageUnavailable };
    }
    return { code: "internal", message: copy.codes.internal };
  }

  scope.addEventListener("message", (event) => {
    const request = event.data as EnrollRequest;
    if (typeof request !== "object" || request === null || typeof request.seq !== "number" || !Object.hasOwn(handlers, request.command)) return;
    const run = handlers[request.command] as (params: unknown) => Promise<unknown>;
    void serial(() => run(request.params ?? {})).then(
      (result) => scope.postMessage({ seq: request.seq, ok: true, result } satisfies EnrollReply),
      (error: unknown) => scope.postMessage({ seq: request.seq, ok: false, ...describe(error) } satisfies EnrollReply),
    );
  });

  scope.postMessage({ enrollReady: true });
}
