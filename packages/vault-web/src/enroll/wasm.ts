// The typed boundary onto the enrollment additions of the vault core (roster, passkey). The app
// loads the generated package and passes its bindings in, as for `bindVaultWasm`; this file never imports the module by
// path. The core does every derivation, signature, key wrap and transcript check. This file converts JSON, validates the
// shape that comes back, zeroes inputs after use and turns a thrown `code: message` into an EnrollError.
import { encodeForCore } from "../envelope-json.js";
import { assertKdfSupported, loadedBindings, type VaultCoreHandle, type VaultCoreStatic, type WasmBindings } from "../wasm.js";
import { type Envelope, isRecord, type PersistedVault } from "../types.js";
import { EnrollError, enrollCoded } from "./errors.js";
import { isHexOf, isName, type RosterPin } from "./types.js";

// ---------------------------------------------------------------------------------------------------------------
// The module's surface for enrollment. Names and signatures mirror the core's exports; strings are JSON, bytes are
// Uint8Array. Key material never crosses out: the core keeps it in wasm linear memory and zeroes it on free().
// ---------------------------------------------------------------------------------------------------------------

/** A core opened with the master password can seal a passkey record. */
export interface EnrollCoreHandle extends VaultCoreHandle {
  sealForPrf(prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, deviceKeysJson: string | undefined): string;
}

export interface EnrollCoreStatic extends VaultCoreStatic {
  open(persistedJson: string, password: string): EnrollCoreHandle;
}

/** The generated package's namespace after `init()`: the vault surface plus the enrollment surface. */
export interface EnrollWasmBindings extends WasmBindings {
  VaultCore: EnrollCoreStatic;
  roster_verify(pinJson: string, entriesJson: string, deviceId: string): string;
  prf_canary_seal(prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string): string;
  prf_canary_open(prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): boolean;
  vault_open_with_prf(persistedJson: string, prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): VaultCoreHandle;
}

// ---------------------------------------------------------------------------------------------------------------
// The typed results the enrollment worker uses.
// ---------------------------------------------------------------------------------------------------------------

export interface RosterVerdict { readonly state: "active" | "revoked" | "absent"; readonly rosterSeq: number; readonly rosterHash: string; readonly generation: number }

/** The enrollment operations, bound to one loader. The sync ones need the loader to have run; the worker always awaits one async call first. */
export interface EnrollWasm {
  /** Replay the signed roster against the pin. Needs no key. Never trusts a server's claim: only the signed chain counts. */
  verifyRoster(pin: RosterPin, entriesJson: string, deviceId: string): Promise<RosterVerdict>;
  sealCanary(output: Uint8Array, contextJson: string, kdfSaltHex: string): Envelope;
  openCanary(output: Uint8Array, contextJson: string, kdfSaltHex: string, envelope: Envelope): boolean;
  sealVaultForPrf(core: EnrollCoreHandle, output: Uint8Array, contextJson: string, kdfSaltHex: string, deviceKeys: Envelope | undefined): Envelope;
  /** Open the stored vault from the PRF envelope and free the core at once. True only if it really opens. */
  trialOpenWithPrf(persisted: PersistedVault, output: Uint8Array, contextJson: string, kdfSaltHex: string, envelope: Envelope): Promise<boolean>;
  /** Open the stored vault with the master password, for the one purpose of sealing a passkey record. */
  openCoreForPrf(persisted: PersistedVault, password: string): Promise<EnrollCoreHandle>;
}

// ---------------------------------------------------------------------------------------------------------------
// Shape guards for what the core returns. Each one is at least as strict as the enrollment worker needs.
// ---------------------------------------------------------------------------------------------------------------

const hasOnly = (v: Record<string, unknown>, keys: readonly string[]): boolean => Object.keys(v).every((k) => keys.includes(k));
const isUint = (v: unknown): v is number => Number.isSafeInteger(v) && (v as number) >= 0;
const isHexText = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]+$/.test(v);
const isSealed = (v: unknown): v is Envelope => isRecord(v) && hasOnly(v, ["n", "c"]) && isHexText(v["n"]) && isHexText(v["c"]);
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

    async openCoreForPrf(persisted, password) {
      const w = await ready();
      try {
        assertKdfSupported(persisted.meta.kdf, w.kdf_capacity_kib());
        return w.VaultCore.open(encodeForCore(persisted), password);
      } catch (error) {
        return enrollCoded(error);
      }
    },
  };
}
