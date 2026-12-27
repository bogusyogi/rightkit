// The enrollment worker. It owns pairing and recovery sessions, the network calls for them, the roster check and the passkey
// (PRF) record. Keys stay in wasm memory (wasm.ts). Termination of this worker discards every session.
//
// Safety rules enforced here and again in the core:
//  - Order. Pairing is a state machine; a message for the wrong step fails the session, it is never "made to fit".
//    Nothing from the approver is acted on before the typed short code matched, except that an early `draft` is held.
//  - Trust anchor. The root device the roster must start from is the one the CONFIRMED offer named. Never the server's.
//  - Revocation is believed only from the signed roster. A server saying "revoked" causes a re-read, never a wipe.
//  - A vault is never overwritten: joining refuses when this browser already holds a header.
import { CiphertextStore, type StoreBackend } from "../store.js";
import type { Envelope, PersistedVault } from "../types.js";
import { type EnrollCopy, EnrollError, enrollCoded } from "./errors.js";
import { type EnrollDatabase, EnrollStoreError, EnrollStore, finishRevocationWipe, withEnrollStore } from "./store.js";
import { type Challenge, enrollTransport, type RecoverySession, recoveryProofMessage } from "./transport.js";
import { ENROLL_LIMITS, b64url, hex, isHexAny, isName, parseInvitation, prfContextOf, unhex, type DeviceRecord, type Invitation, type PairStep, type PrfRecord, type RosterPin } from "./types.js";
import type { EnrollCommandMap, EnrollCommandName, EnrollReply, EnrollRequest, EnrollStatus, PrfCreateOptions } from "./protocol.js";
import type { EnrollCoreHandle, EnrollWasm, JoinResult, PairingHandle, ProofHandle } from "./wasm.js";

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
  /** The database that keeps this browser's device keys, roster pin, passkey record and revocation marker. */
  readonly enrollDatabase: EnrollDatabase;
  /** The sync server's origin, `https://host`. Without one the network calls refuse with `relay`. */
  readonly syncOrigin: string | undefined;
  /** The passkey's relying-party name, and the label that starts the passkey's user name. */
  readonly passkey: { readonly rpName: string; readonly userLabel: string };
  /** The wording the app shows. */
  readonly copy: EnrollCopy;
}

type PairState = {
  step: PairStep;
  inv?: Invitation;
  handle?: PairingHandle;
  deadline: number;
  lastN: number;
  code?: string;
  deviceId?: string;
  error?: string;
};

type RecoverState = {
  step: "idle" | "signed_in";
  account?: string;
  session?: RecoverySession;
};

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

interface BundleBody { readonly roster: unknown[]; readonly sealed: string }

const nowSeconds = () => Math.floor(Date.now() / 1000);
const randomBytes = (n: number): Uint8Array => crypto.getRandomValues(new Uint8Array(n));

/** Start serving enrollment commands. Posts `{ enrollReady: true }` once every handler is installed. */
export function startEnrollWorker(deps: EnrollWorkerDeps): void {
  const { scope, wasm, copy } = deps;
  const net = enrollTransport(deps.syncOrigin);

  // Session state. All of it is memory only and dies with the worker.
  const pair: PairState = { step: "idle", deadline: 0, lastN: 0 };
  const recover: RecoverState = { step: "idle" };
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

  /** Whether a recovery was begun on this browser and not yet ended by `recovery.saved`. */
  async function recoveryPending(): Promise<{ pending: boolean }> {
    const vault = await packageStore();
    return { pending: (await vault.readSync()).recoveryRecord !== undefined };
  }

  function resetPair(step: PairStep = "idle", error?: string): void {
    pair.handle?.dispose();
    delete pair.handle;
    delete pair.inv;
    delete pair.code;
    delete pair.deviceId;
    pair.step = step;
    pair.lastN = 0;
    pair.deadline = 0;
    if (error !== undefined) pair.error = error; else delete pair.error;
  }

  function resetRecover(): void {
    delete recover.session;
    delete recover.account;
    recover.step = "idle";
  }

  function resetPrf(): void {
    if (prf.timer !== undefined) clearTimeout(prf.timer);
    try { prf.core?.free(); } catch { /* freed */ }
    delete prf.core; delete prf.persisted; delete prf.account; delete prf.deviceId; delete prf.deviceKeys; delete prf.prfSalt;
    delete prf.kdfSalt; delete prf.credentialId; delete prf.envelope; delete prf.canary; delete prf.timer;
    prf.stage = "idle";
    prf.deadline = 0;
  }

  // Commands run one at a time. A poll and a confirm may not interleave inside a session.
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
      pair: { step: pair.step, ...(pair.code ? { code: pair.code } : {}), ...(pair.deviceId ? { deviceId: pair.deviceId } : {}), ...(pair.error ? { error: pair.error } : {}) },
      recover: { step: recover.step },
      prf: record ? { present: true, credentialId: record.credentialId, prfSalt: record.prfSalt } : { present: false },
    };
  }

  async function requireNoVault(): Promise<void> {
    if (await withEnroll((s) => s.readRevoked()).then((m) => m !== undefined)) throw new EnrollError("revoked");
    if (await holdsVault()) throw new EnrollError("invalid", copy.hasVault);
  }

  /** Write the joined vault: device record first, then the vault header with its sync records. A failure leaves neither. */
  async function persistJoin(account: string, joined: JoinResult): Promise<void> {
    if (joined.meta.vaultId !== account) throw new EnrollError("bundle_invalid");
    const record: DeviceRecord = { account, deviceId: joined.meta.deviceId, keys: joined.deviceKeys, pin: joined.pin, enrolledAt: nowSeconds() };
    await withEnroll(async (s) => {
      await s.eraseDeviceMaterial(); // nothing of an earlier vault may be inherited
      await s.putDevice(record);
    });
    const vault = await packageStore();
    try {
      if ((await vault.readMeta()) !== undefined) throw new EnrollError("invalid");
      await vault.beginJoined(joined.meta, joined.deviceKeys, joined.pin);
    } catch (error) {
      await withEnroll((s) => s.eraseDeviceMaterial());
      throw error;
    }
    await withEnroll((s) => s.clearRevoked());
  }

  // -------------------------------------------------------------------------------------------------------------
  // Pairing
  // -------------------------------------------------------------------------------------------------------------

  function parseBundleBody(body: string): BundleBody {
    let v: unknown;
    try { v = JSON.parse(body); } catch { throw new EnrollError("bundle_invalid"); }
    const r = v as Partial<BundleBody> | null;
    if (typeof r !== "object" || r === null || !Array.isArray(r.roster) || r.roster.length === 0 || r.roster.length > ENROLL_LIMITS.rosterEntries ||
        typeof r.sealed !== "string" || r.sealed.length > ENROLL_LIMITS.relayBodyChars || !isHexAny(r.sealed, ENROLL_LIMITS.relayBodyChars)) throw new EnrollError("bundle_invalid");
    return { roster: r.roster, sealed: r.sealed };
  }

  function failPair(error: unknown): never {
    const e = error instanceof EnrollError ? error : new EnrollError("internal");
    resetPair("failed", e.code);
    throw e;
  }

  async function pairStart({ invitation }: { invitation: string }): Promise<EnrollStatus> {
    if (pair.step !== "idle" && pair.step !== "failed") resetPair();
    const inv = parseInvitation(invitation);
    if (!inv) throw new EnrollError("invalid", copy.invitationInvalid);
    await requireNoVault();
    resetPair();
    try {
      const handle = await wasm.startPairing(inv.account);
      pair.handle = handle;
      pair.inv = inv;
      pair.deviceId = handle.deviceId();
      pair.deadline = Date.now() + ENROLL_LIMITS.pairTtlMs;
      await net.postPair(inv, "request", handle.requestJson);
      pair.step = "waiting_offer";
    } catch (error) {
      failPair(error);
    }
    return status();
  }

  async function pairPoll(): Promise<EnrollStatus> {
    const { handle, inv } = pair;
    if (!handle || !inv || pair.step === "idle" || pair.step === "failed" || pair.step === "ready" || pair.step === "joined") return status();
    if (Date.now() > pair.deadline) failPair(new EnrollError("expired"));
    // A read that fails or comes back malformed changes nothing and is retried at the next poll. A relay can always stall
    // a session; it cannot make this side accept anything. Only expiry ends it.
    let page: Awaited<ReturnType<typeof net.fetchPair>>;
    try {
      page = await net.fetchPair(inv, pair.lastN);
    } catch (error) {
      if (error instanceof EnrollError && error.code === "expired") failPair(error);
      return status();
    }
    try {
      let previous = pair.lastN;
      for (const m of page.messages) {
        if (m.n <= previous) throw new EnrollError("relay"); // out of order or replayed
        if (m.kind === "draft" && pair.step === "compare") break; // hold it until this side's code is typed
        previous = m.n;
        pair.lastN = m.n;
        if (m.kind === "offer" && pair.step === "waiting_offer") {
          const { revealJson, code } = handle.receiveOffer(m.body);
          await net.postPair(inv, "reveal", revealJson);
          pair.code = code;
          pair.step = "compare";
        } else if (m.kind === "draft" && pair.step === "waiting_draft") {
          const signature = handle.countersign(m.body);
          await net.postPair(inv, "countersignature", hex(signature));
          pair.step = "waiting_bundle";
        } else if (m.kind === "bundle" && pair.step === "waiting_bundle") {
          const body = parseBundleBody(m.body);
          handle.acceptEnrollment(JSON.stringify(body.roster), unhex(body.sealed), inv.slot);
          pair.step = "ready";
          delete pair.code;
          break;
        } else {
          throw new EnrollError("pair_order");
        }
      }
    } catch (error) {
      failPair(error);
    }
    return status();
  }

  async function pairConfirm({ typed }: { typed: string }): Promise<EnrollStatus> {
    if (pair.step !== "compare" || !pair.handle) throw new EnrollError("pair_order");
    if (typed.length > 32) throw new EnrollError("invalid");
    try {
      pair.handle.confirmCode(typed);
      pair.step = "waiting_draft";
    } catch (error) {
      if (error instanceof EnrollError && error.code === "pair_mismatch") throw error; // the core counts the tries
      failPair(error); // burned, or anything else: the session is over
    }
    return status();
  }

  async function pairFinish({ password, secretKey }: { password: string; secretKey: string }): Promise<{ account: string }> {
    const { handle, inv } = pair;
    if (pair.step !== "ready" || !handle || !inv) throw new EnrollError("pair_order");
    if (password.length === 0 || password.length > 1024) throw new EnrollError("invalid");
    if (secretKey.trim() === "") throw new EnrollError("secret_key_needed");
    // The core checks the header's root key against the root key the approver sealed. A wrong password is not a failure of
    // the session: the person may try again, the keys stay inside the session.
    try {
      const joined = handle.finishJoin(password, secretKey.trim());
      await requireNoVault();
      await persistJoin(inv.account, joined);
    } catch (error) {
      // These cannot succeed on a retry, so the session ends. Anything else leaves it ready.
      if (error instanceof EnrollError && (error.code === "pair_order" || error.code === "roster_invalid" || error.code === "bundle_invalid")) failPair(error);
      throw error;
    }
    resetPair("joined");
    return { account: inv.account };
  }

  // -------------------------------------------------------------------------------------------------------------
  // Recovery
  // -------------------------------------------------------------------------------------------------------------

  async function recoverCode({ account, code }: { account: string; code: string }): Promise<EnrollStatus> {
    if (!isName(account) || code.length === 0 || code.length > 128) throw new EnrollError("invalid");
    await requireNoVault();
    resetRecover();
    // The code goes into the core as a derivation input only. What leaves is a lookup id and a signature over a server
    // challenge bound to account, audience and expiry. The code itself is never an argument to the network layer.
    const proof: ProofHandle = await wasm.deriveRecoveryProof(code.trim(), account);
    try {
      const lookup = proof.lookupId();
      const challenge: Challenge = await net.recoveryChallenge(account, lookup);
      const signature = proof.sign(recoveryProofMessage(account, lookup, challenge));
      recover.session = await net.recoverySession(account, lookup, challenge, hex(signature));
    } finally {
      proof.dispose();
    }
    recover.account = account;
    recover.step = "signed_in";
    return status();
  }

  // Recovery on the vault package: this worker keeps the sign-in token and does the two network calls; the vault worker
  // does the cryptography and the local write in `recovery.prepare`, `recovery.finish` and `recovery.saved`.
  async function recoverBundle(): Promise<{ bundle: string }> {
    if (recover.step !== "signed_in" || !recover.session) throw new EnrollError("pair_order");
    return { bundle: await net.recoveryBundle(recover.session.token) };
  }

  async function recoverSend({ entryJson, statementJson, newVerifier }: { entryJson: string; statementJson: string; newVerifier: string }): Promise<{ sent: true }> {
    if (recover.step !== "signed_in" || !recover.session) throw new EnrollError("pair_order");
    if (entryJson.length === 0 || statementJson.length === 0 || newVerifier.length === 0) throw new EnrollError("invalid");
    await net.recoveryEnroll(recover.session.token, entryJson, statementJson, newVerifier);
    resetRecover();
    return { sent: true };
  }

  // -------------------------------------------------------------------------------------------------------------
  // Roster, lock and revoke
  // -------------------------------------------------------------------------------------------------------------

  /**
   * Whose revocation a roster is checked for: the joined device's record, or else the header and sync pin a recovery
   * wrote, which come with no device record. Only the record's pin advances here; the sync core keeps its own state.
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
      resetPair(); resetRecover(); resetPrf();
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

  async function prfBegin({ password, secretKey }: { password: string; secretKey: string }): Promise<PrfCreateOptions> {
    resetPrf();
    if (password.length === 0 || password.length > 1024) throw new EnrollError("invalid");
    const persisted: PersistedVault | undefined = await (await packageStore()).readVault();
    if (!persisted) throw new EnrollError("invalid", copy.noVault);
    const device = await withEnroll((s) => s.readDevice());
    const vaultSync = await (await packageStore()).readSync();
    // Validation gate: a core is opened with the password AND the Secret Key, here, now. A PRF record can be built from no
    // other starting point, and the core refuses `sealForPrf` on a core that was not opened this way.
    const core = await wasm.openCoreForPrf(persisted, password, secretKey);
    prf.core = core;
    prf.persisted = persisted;
    prf.account = persisted.meta.vaultId;
    prf.deviceId = persisted.meta.deviceId;
    if (device && device.account === persisted.meta.vaultId && device.deviceId === persisted.meta.deviceId) {
      prf.deviceKeys = device.keys;
    } else if (vaultSync.deviceKeys) {
      // A recovered browser holds its sealed device keys in the vault store's sync records rather than in the enroll store.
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
    pair_start: pairStart,
    pair_poll: pairPoll,
    pair_confirm: pairConfirm,
    pair_finish: pairFinish,
    pair_cancel: async () => { resetPair(); return status(); },
    recover_code: recoverCode,
    recover_cancel: async () => { resetRecover(); return status(); },
    recover_bundle: recoverBundle,
    recover_send: recoverSend,
    recovery_pending: recoveryPending,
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
