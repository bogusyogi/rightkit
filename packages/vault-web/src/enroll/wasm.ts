// The typed boundary onto the enrollment additions of the vault core (pairing, recovery sign-in, roster, passkey). The app
// loads the generated package and passes its bindings in, as for `bindVaultWasm`; this file never imports the module by
// path. The core does every derivation, signature, key wrap and transcript check. This file converts JSON, validates the
// shape that comes back, zeroes inputs after use and turns a thrown `code: message` into an EnrollError.
import { encodeForCore } from "../envelope-json.js";
import { assertKdfSupported, loadedBindings, MAX_REVISIONS, type VaultCoreHandle, type VaultCoreStatic, type WasmBindings } from "../wasm.js";
import { type Envelope, type KdfParams, isRecord, isVaultMeta, type PersistedVault, type VaultMeta } from "../types.js";
import { EnrollError, enrollCoded } from "./errors.js";
import { isHexOf, isName, type RosterPin, type RosterState } from "./types.js";

// ---------------------------------------------------------------------------------------------------------------
// The module's surface for enrollment. Names and signatures mirror the core's exports; strings are JSON, bytes are
// Uint8Array. Key material never crosses out: the core keeps it in wasm linear memory and zeroes it on free().
// ---------------------------------------------------------------------------------------------------------------

export interface PairingNewHandle {
  deviceId(): string;
  receiveOffer(offerJson: string): string;
  confirmCode(typed: string): void;
  countersign(draftJson: string): Uint8Array;
  acceptEnrollment(rosterJson: string, sealedBundle: Uint8Array, slot: string): string;
  finishJoin(password: string, secretKeyKit: string): string;
  free(): void;
}

export interface PairingNewStatic {
  start(account: string): { session: PairingNewHandle; requestJson: string };
}

export interface RecoveryProofHandle {
  lookupId(): string;
  sign(message: string): Uint8Array;
  free(): void;
}

export interface RecoveryProofStatic {
  derive(code: string, account: string): RecoveryProofHandle;
}

/** A core opened with password and Secret Key can seal a passkey record. */
export interface EnrollCoreHandle extends VaultCoreHandle {
  sealForPrf(prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, deviceKeysJson: string | undefined): string;
}

export interface EnrollCoreStatic extends VaultCoreStatic {
  open(persistedJson: string, password: string, secretKeyKit: string | undefined): EnrollCoreHandle;
}

/** The generated package's namespace after `init()`: the vault surface plus the enrollment surface. */
export interface EnrollWasmBindings extends WasmBindings {
  VaultCore: EnrollCoreStatic;
  PairingNew: PairingNewStatic;
  RecoveryProof: RecoveryProofStatic;
  roster_verify(pinJson: string, entriesJson: string, deviceId: string): string;
  prf_canary_seal(prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string): string;
  prf_canary_open(prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): boolean;
  vault_open_with_prf(persistedJson: string, prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): VaultCoreHandle;
}

// ---------------------------------------------------------------------------------------------------------------
// The typed results the enrollment worker uses.
// ---------------------------------------------------------------------------------------------------------------

export interface JoinResult { readonly meta: VaultMeta; readonly deviceKeys: Envelope; readonly pin: RosterPin }
export interface Enrollment { readonly rosterSeq: number; readonly rosterHash: string; readonly rootDevice: string; readonly generation: number; readonly kdf: KdfParams }

export interface PairingHandle {
  readonly requestJson: string;
  deviceId(): string;
  receiveOffer(offerJson: string): { revealJson: string; code: string };
  confirmCode(typed: string): void;
  countersign(draftJson: string): Uint8Array;
  acceptEnrollment(rosterJson: string, bundle: Uint8Array, slot: string): Enrollment;
  finishJoin(password: string, secretKey: string): JoinResult;
  dispose(): void;
}

export interface ProofHandle {
  lookupId(): string;
  sign(message: string): Uint8Array;
  dispose(): void;
}

export interface RosterVerdict { readonly state: RosterState; readonly rosterSeq: number; readonly rosterHash: string; readonly generation: number }

/** The enrollment operations, bound to one loader. The sync ones need the loader to have run; the worker always awaits one async call first. */
export interface EnrollWasm {
  startPairing(account: string): Promise<PairingHandle>;
  deriveRecoveryProof(code: string, account: string): Promise<ProofHandle>;
  /** Replay the signed roster against the pin. Needs no key. Never trusts a server's claim: only the signed chain counts. */
  verifyRoster(pin: RosterPin, entriesJson: string, deviceId: string): Promise<RosterVerdict>;
  sealCanary(output: Uint8Array, contextJson: string, kdfSaltHex: string): Envelope;
  openCanary(output: Uint8Array, contextJson: string, kdfSaltHex: string, envelope: Envelope): boolean;
  sealVaultForPrf(core: EnrollCoreHandle, output: Uint8Array, contextJson: string, kdfSaltHex: string, deviceKeys: Envelope | undefined): Envelope;
  /** Open the stored vault from the PRF envelope and free the core at once. True only if it really opens. */
  trialOpenWithPrf(persisted: PersistedVault, output: Uint8Array, contextJson: string, kdfSaltHex: string, envelope: Envelope): Promise<boolean>;
  /** Open the stored vault with the password and Secret Key, for the one purpose of sealing a passkey record. */
  openCoreForPrf(persisted: PersistedVault, password: string, secretKey: string): Promise<EnrollCoreHandle>;
}

// ---------------------------------------------------------------------------------------------------------------
// Shape guards for what the core returns. Each one is at least as strict as the enrollment worker needs.
// ---------------------------------------------------------------------------------------------------------------

const hasOnly = (v: Record<string, unknown>, keys: readonly string[]): boolean => Object.keys(v).every((k) => keys.includes(k));
const isUint = (v: unknown): v is number => Number.isSafeInteger(v) && (v as number) >= 0;
const isHexText = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]+$/.test(v);
const isSealed = (v: unknown): v is Envelope => isRecord(v) && hasOnly(v, ["n", "c"]) && isHexText(v["n"]) && isHexText(v["c"]);
const isKdf = (v: unknown): v is KdfParams => isRecord(v) && isUint(v["memoryKib"]) && isUint(v["iterations"]) && isUint(v["lanes"]);
const isPin = (v: unknown): v is RosterPin => isRecord(v) && isName(v["rootDevice"]) && isUint(v["rosterSeq"]) && isHexOf(v["rosterHash"], 32) && isUint(v["generation"]);
const isOffer = (v: unknown): v is { revealJson: string; code: string } => isRecord(v) && typeof v["revealJson"] === "string" && typeof v["code"] === "string" && /^\d{6}$/.test(v["code"]);
const isEnrollment = (v: unknown): v is Enrollment => isRecord(v) && isUint(v["rosterSeq"]) && isHexOf(v["rosterHash"], 32) && isName(v["rootDevice"]) && isUint(v["generation"]) && isKdf(v["kdf"]);
const isJoin = (v: unknown): v is JoinResult => isRecord(v) && isVaultMeta(v["meta"]) && isSealed(v["deviceKeys"]) && isPin(v["pin"]);
const isVerdict = (v: unknown): v is RosterVerdict =>
  isRecord(v) && (v["state"] === "active" || v["state"] === "revoked" || v["state"] === "absent") && isUint(v["rosterSeq"]) && isHexOf(v["rosterHash"], 32) && isUint(v["generation"]);

function parse<T>(json: string, ok: (v: unknown) => v is T): T {
  let value: unknown;
  try { value = JSON.parse(json); } catch { throw new EnrollError("internal"); }
  if (!ok(value)) throw new EnrollError("internal");
  return value;
}

/** Runs `work` with a 32-byte PRF output and zeroes the output on every path. */
function usingOutput<T>(output: Uint8Array, work: () => T): T {
  if (output.length !== 32) { output.fill(0); throw new EnrollError("unsupported"); }
  try { return work(); } catch (e) { return enrollCoded(e); } finally { output.fill(0); }
}

/** Bind the enrollment operations to a loader. The loader runs once, on first use, and a module with the wrong ABI is refused. */
export function bindEnrollWasm(load: () => Promise<EnrollWasmBindings>): EnrollWasm {
  const bindings = loadedBindings(load);
  let current: EnrollWasmBindings | undefined;
  const ready = async (): Promise<EnrollWasmBindings> => {
    const loaded = await bindings();
    current = loaded;
    return loaded;
  };
  const now = (): EnrollWasmBindings => {
    if (current === undefined) throw new EnrollError("internal");
    return current;
  };

  return {
    async startPairing(account) {
      const w = await ready();
      try {
        const made = w.PairingNew.start(account);
        const s = made.session;
        return {
          requestJson: made.requestJson,
          deviceId: () => { try { return s.deviceId(); } catch (e) { return enrollCoded(e); } },
          receiveOffer: (offer) => { try { return parse(s.receiveOffer(offer), isOffer); } catch (e) { return enrollCoded(e); } },
          confirmCode: (typed) => { try { s.confirmCode(typed); } catch (e) { enrollCoded(e); } },
          countersign: (draft) => { try { return s.countersign(draft); } catch (e) { return enrollCoded(e); } },
          acceptEnrollment: (roster, bundle, slot) => {
            try {
              const out = parse(s.acceptEnrollment(roster, bundle, slot), isEnrollment);
              assertKdfSupported(out.kdf, w.kdf_capacity_kib());
              return out;
            } catch (e) { return enrollCoded(e); }
          },
          finishJoin: (password, secretKey) => { try { return parse(s.finishJoin(password, secretKey), isJoin); } catch (e) { return enrollCoded(e); } },
          dispose: () => { try { s.free(); } catch { /* already freed */ } },
        };
      } catch (error) {
        return enrollCoded(error);
      }
    },

    async deriveRecoveryProof(code, account) {
      const w = await ready();
      try {
        const p = w.RecoveryProof.derive(code, account);
        return {
          lookupId: () => p.lookupId(),
          sign: (message) => { try { return p.sign(message); } catch (e) { return enrollCoded(e); } },
          dispose: () => { try { p.free(); } catch { /* freed */ } },
        };
      } catch (error) {
        return enrollCoded(error);
      }
    },

    async verifyRoster(pin, entriesJson, deviceId) {
      const w = await ready();
      try {
        const out = parse(w.roster_verify(JSON.stringify(pin), entriesJson, deviceId), isVerdict);
        // The core already refuses a lower head. This is the same rule again at the edge: a pin only ever rises.
        if (out.rosterSeq < pin.rosterSeq || out.generation < pin.generation) throw new EnrollError("rollback");
        return out;
      } catch (error) {
        return enrollCoded(error);
      }
    },

    sealCanary: (output, contextJson, kdfSaltHex) =>
      usingOutput(output, () => parse(now().prf_canary_seal(output, contextJson, kdfSaltHex), isSealed)),

    openCanary: (output, contextJson, kdfSaltHex, envelope) =>
      usingOutput(output, () => now().prf_canary_open(output, contextJson, kdfSaltHex, JSON.stringify(envelope)) === true),

    sealVaultForPrf: (core, output, contextJson, kdfSaltHex, deviceKeys) =>
      usingOutput(output, () => parse(core.sealForPrf(output, contextJson, kdfSaltHex, deviceKeys ? JSON.stringify(deviceKeys) : undefined), isSealed)),

    async trialOpenWithPrf(persisted, output, contextJson, kdfSaltHex, envelope) {
      // A failed load must not leave the caller's copy of the output behind.
      const w = await ready().catch((e: unknown) => { output.fill(0); throw e; });
      try {
        return usingOutput(output, () => {
          const core = w.vault_open_with_prf(encodeForCore(persisted), output, contextJson, kdfSaltHex, JSON.stringify(envelope));
          core.free();
          return true;
        });
      } catch (error) {
        if (error instanceof EnrollError && (error.code === "unlock_failed" || error.code === "stale_prf")) return false;
        return enrollCoded(error);
      }
    },

    async openCoreForPrf(persisted, password, secretKey) {
      const w = await ready();
      try {
        if (secretKey.trim() === "") throw new EnrollError("secret_key_needed");
        if (persisted.revisions.length > MAX_REVISIONS) throw new EnrollError("memory");
        assertKdfSupported(persisted.meta.kdf, w.kdf_capacity_kib());
        return w.VaultCore.open(encodeForCore(persisted), password, secretKey.trim());
      } catch (error) {
        return enrollCoded(error);
      }
    },
  };
}
