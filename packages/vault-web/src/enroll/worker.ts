// The enrollment worker. It owns the roster revocation check and the passkey (PRF) record of a browser that already holds a
// vault. Keys stay in wasm memory (wasm.ts). Termination of this worker discards every session.
//
// Safety rules enforced here and again in the core:
//  - Revocation is believed only from the signed roster. A server saying "revoked" causes a re-read, never a wipe.
//  - A passkey record is made only from a vault just opened with the master password, and stored only after two ceremonies.
import { CiphertextStore, type StoreBackend } from "../store.js";
import type { Envelope, PersistedVault } from "../types.js";
import { type EnrollCopy, EnrollError, enrollCoded } from "./errors.js";
import { type EnrollDatabase, EnrollStoreError, EnrollStore, finishRevocationWipe, withEnrollStore } from "./store.js";
import { ENROLL_LIMITS, b64url, hex, prfContextOf, type DeviceRecord, type PrfRecord, type RosterPin } from "./types.js";
import type { EnrollCommandMap, EnrollCommandName, EnrollReply, EnrollRequest, EnrollStatus, PrfCreateOptions } from "./protocol.js";
import type { EnrollCoreHandle, EnrollWasm } from "./wasm.js";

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

type PrfState = {
  stage: "idle" | "begun" | "registered";
  core?: EnrollCoreHandle;
  persisted?: PersistedVault;
  account?: string;
  deviceId?: string;
  deviceKeys?: Envelope;
  prfSalt?: string;
  kdfSalt?: string;
  credentialId?: string;
  envelope?: Envelope;
  canary?: Envelope;
  deadline: number;
  timer?: ReturnType<typeof setTimeout>;
};

const nowSeconds = () => Math.floor(Date.now() / 1000);
const randomBytes = (n: number): Uint8Array => crypto.getRandomValues(new Uint8Array(n));

/** Start serving enrollment commands. Posts `{ enrollReady: true }` once every handler is installed. */
export function startEnrollWorker(deps: EnrollWorkerDeps): void {
  const { scope, wasm, copy } = deps;
  // Session state. All of it is memory only and dies with the worker.
  const prf: PrfState = { stage: "idle", deadline: 0 };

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
    if (prf.timer !== undefined) clearTimeout(prf.timer);
    try { prf.core?.free(); } catch { /* freed */ }
    delete prf.core; delete prf.persisted; delete prf.account; delete prf.deviceId; delete prf.deviceKeys; delete prf.prfSalt;
    delete prf.kdfSalt; delete prf.credentialId; delete prf.envelope; delete prf.canary; delete prf.timer;
    prf.stage = "idle";
    prf.deadline = 0;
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

  function prfAlive(stage: PrfState["stage"]): void {
    if (prf.stage !== stage || !prf.core || Date.now() > prf.deadline) {
      resetPrf();
      throw new EnrollError("expired");
    }
  }

  async function prfBegin({ password }: { password: string }): Promise<PrfCreateOptions> {
    resetPrf();
    if (password.length === 0 || password.length > 1024) throw new EnrollError("invalid");
    const persisted: PersistedVault | undefined = await (await packageStore()).readVault();
    if (!persisted) throw new EnrollError("invalid", copy.noVault);
    const device = await withEnroll((s) => s.readDevice());
    const vaultSync = await (await packageStore()).readSync();
    // Validation gate: a core is opened with the master password, here, now. A PRF record can be built from no other
    // starting point, and the core refuses `sealForPrf` on a core that was not opened this way.
    const core = await wasm.openCoreForPrf(persisted, password);
    prf.core = core;
    prf.persisted = persisted;
    prf.account = persisted.meta.vaultId;
    prf.deviceId = persisted.meta.deviceId;
    if (device && device.account === persisted.meta.vaultId && device.deviceId === persisted.meta.deviceId) {
      prf.deviceKeys = device.keys;
    } else if (vaultSync.deviceKeys) {
      // A browser that made its vault holds its sealed device keys in the vault store's sync records.
      prf.deviceKeys = vaultSync.deviceKeys;
    }
    prf.prfSalt = hex(randomBytes(32));
    prf.kdfSalt = hex(randomBytes(32));
    prf.deadline = Date.now() + ENROLL_LIMITS.prfWindowMs;
    prf.timer = setTimeout(resetPrf, ENROLL_LIMITS.prfWindowMs);
    prf.stage = "begun";
    return {
      rpName: deps.passkey.rpName,
      userId: b64url(randomBytes(16)),
      userName: `${deps.passkey.userLabel} ${persisted.meta.deviceId.slice(0, 12)}`,
      challenge: b64url(randomBytes(32)),
      prfSalt: prf.prfSalt,
    };
  }

  async function prfRegister({ credentialId, output }: { credentialId: string; output: Uint8Array }): Promise<{ verifyChallenge: string }> {
    try {
      prfAlive("begun");
      if (!/^[A-Za-z0-9_-]{1,1024}$/.test(credentialId) || !(output instanceof Uint8Array)) throw new EnrollError("invalid");
      const { core, account, deviceId, kdfSalt } = prf;
      if (!core || !account || !deviceId || !kdfSalt) throw new EnrollError("expired");
      // Each use of the output gets its own copy; every copy is zeroed by the call that consumed it.
      const vaultCtx = prfContextOf(account, deviceId, credentialId, "vault");
      const canaryCtx = prfContextOf(account, deviceId, credentialId, "canary");
      prf.envelope = wasm.sealVaultForPrf(core, output.slice(), vaultCtx, kdfSalt, prf.deviceKeys);
      prf.canary = wasm.sealCanary(output.slice(), canaryCtx, kdfSalt);
      prf.credentialId = credentialId;
      prf.stage = "registered";
      return { verifyChallenge: b64url(randomBytes(32)) };
    } catch (error) {
      resetPrf();
      return enrollCoded(error);
    } finally {
      output.fill(0);
    }
  }

  async function prfVerify({ output }: { output: Uint8Array }): Promise<{ enabled: true }> {
    try {
      prfAlive("registered");
      const { account, deviceId, kdfSalt, prfSalt, credentialId, envelope, canary, persisted } = prf;
      if (!account || !deviceId || !kdfSalt || !prfSalt || !credentialId || !envelope || !canary || !persisted || !(output instanceof Uint8Array)) throw new EnrollError("expired");
      // A second, fresh ceremony must reproduce the same PRF output. Two proofs before anything is stored:
      //  1. the canary sealed under the first output opens under this one;
      //  2. the real envelope opens the stored vault under this one.
      const canaryOk = wasm.openCanary(output.slice(), prfContextOf(account, deviceId, credentialId, "canary"), kdfSalt, canary);
      if (!canaryOk) throw new EnrollError("unsupported");
      const vaultOk = await wasm.trialOpenWithPrf(persisted, output.slice(), prfContextOf(account, deviceId, credentialId, "vault"), kdfSalt, envelope);
      if (!vaultOk) throw new EnrollError("unsupported");
      const record: PrfRecord = { version: 1, account, deviceId, credentialId, prfSalt, kdfSalt, envelope, createdAt: nowSeconds() };
      await withEnroll((s) => s.putPrf(record));
      resetPrf();
      return { enabled: true };
    } catch (error) {
      resetPrf(); // nothing is stored on any failure; the record exists only after both proofs
      return enrollCoded(error);
    } finally {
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
