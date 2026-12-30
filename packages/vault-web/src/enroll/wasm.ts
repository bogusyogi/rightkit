// The typed boundary onto the enrollment additions of the vault core (roster, passkey). The app
// loads the generated package and passes its bindings in, as for `bindVaultWasm`; this file never imports the module by
// path. The core does every derivation, signature, key wrap and transcript check, and runs the passkey enrolment. This
// file converts JSON, validates the shape that comes back and turns a thrown `code: message` into an EnrollError.
import { encodeForCore } from "../envelope-json.js";
import { coded, loadedBindings, type VaultCoreHandle, type WasmBindings } from "../wasm.js";
import { type Envelope, isRecord, type PersistedVault } from "../types.js";
import { EnrollError, enrollCoded } from "./errors.js";
import { isHexOf, type DeviceRecord, type PrfRecord, type RosterPin } from "./types.js";
import type { PrfCreateOptions } from "./protocol.js";

// ---------------------------------------------------------------------------------------------------------------
// The module's surface for enrollment. Names and signatures mirror the core's exports; strings are JSON, bytes are
// Uint8Array. Key material never crosses out: the core keeps it in wasm linear memory and zeroes it on free().
// ---------------------------------------------------------------------------------------------------------------

/** The generated `PrfEnrollmentMachine` (`prf_enroll.rs`): the steps, their order, their deadline and what is held. */
export interface PrfEnrollmentHandle {
  begin(persistedJson: string, password: string, deviceRecordJson: string | undefined, syncDeviceKeysJson: string | undefined, namesJson: string, nowMs: number): string;
  beginUnlocked(core: VaultCoreHandle, persistedJson: string, deviceRecordJson: string | undefined, syncDeviceKeysJson: string | undefined, namesJson: string, nowMs: number): string;
  register(credentialId: string, output: Uint8Array, nowMs: number): string;
  verify(output: Uint8Array, nowMs: number): string;
  remainingMs(nowMs: number): number;
  reset(): void;
  free(): void;
}

/** The generated package's namespace after `init()`: the vault surface plus the enrollment surface. */
export interface EnrollWasmBindings extends WasmBindings {
  PrfEnrollmentMachine: new () => PrfEnrollmentHandle;
  roster_verify(pinJson: string, entriesJson: string, deviceId: string): string;
  vault_open_with_prf(persistedJson: string, prfOutput: Uint8Array, contextJson: string, kdfSaltHex: string, envelopeJson: string): VaultCoreHandle;
}

// ---------------------------------------------------------------------------------------------------------------
// The typed results the enrollment worker uses.
// ---------------------------------------------------------------------------------------------------------------

export interface RosterVerdict { readonly state: string; readonly rosterSeq: number; readonly rosterHash: string; readonly generation: number }

/** What `begin` reads: the stored records as they are, and the passkey's names. */
export interface PrfBeginInput {
  readonly persisted: PersistedVault;
  readonly password: string;
  readonly device: DeviceRecord | undefined;
  readonly syncDeviceKeys: Envelope | undefined;
  readonly rpName: string;
  readonly userLabel: string;
}

/** What `beginUnlocked` reads beside the open vault. */
export type PrfUnlockedInput = Omit<PrfBeginInput, "password">;

/** One passkey-unlock enrolment. The core refuses a step out of order or too late, and drops what it holds. */
export interface PrfEnrollmentSteps {
  begin(input: PrfBeginInput, nowMs: number): PrfCreateOptions;
  /** `begin` for the open vault `core`. A refusal is a `CoreError` with the core's code, `password_required` among them. */
  beginUnlocked(core: VaultCoreHandle, input: PrfUnlockedInput, nowMs: number): PrfCreateOptions;
  register(credentialId: string, output: Uint8Array, nowMs: number): { verifyChallenge: string };
  /** The record to store. */
  verify(output: Uint8Array, nowMs: number): PrfRecord;
  remainingMs(nowMs: number): number;
  reset(): void;
}

/** The enrollment operations, bound to one loader. */
export interface EnrollWasm {
  /** Replay the signed roster against the pin. Needs no key. Never trusts a server's claim: only the signed chain counts. */
  verifyRoster(pin: RosterPin, entriesJson: string, deviceId: string): Promise<RosterVerdict>;
  prfEnrollment(): Promise<PrfEnrollmentSteps>;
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
const isText = (v: unknown): v is string => typeof v === "string" && v !== "";
const isOptions = (v: unknown): v is PrfCreateOptions =>
  isRecord(v) && ["rpName", "userId", "userName", "challenge", "prfSalt"].every((k) => isText(v[k]));
const isVerify = (v: unknown): v is { verifyChallenge: string } => isRecord(v) && isText(v["verifyChallenge"]);
const isPrfRecord = (v: unknown): v is PrfRecord =>
  isRecord(v) && v["version"] === 1 && ["account", "deviceId", "credentialId", "prfSalt", "kdfSalt"].every((k) => isText(v[k])) &&
  isSealed(v["envelope"]) && isUint(v["createdAt"]);

function parse<T>(json: string, ok: (v: unknown) => v is T): T {
  let value: unknown;
  try { value = JSON.parse(json); } catch { throw new EnrollError("internal"); }
  if (!ok(value)) throw new EnrollError("internal");
  return value;
}

function step<T>(ok: (v: unknown) => v is T, work: () => string): T {
  let json: string;
  try { json = work(); } catch (error) { return enrollCoded(error); }
  return parse(json, ok);
}

function steps(machine: PrfEnrollmentHandle): PrfEnrollmentSteps {
  return {
    begin: ({ persisted, password, device, syncDeviceKeys, rpName, userLabel }, nowMs) =>
      step(isOptions, () => machine.begin(encodeForCore(persisted), password, device && JSON.stringify(device), syncDeviceKeys && JSON.stringify(syncDeviceKeys), JSON.stringify({ rpName, userLabel }), nowMs)),
    beginUnlocked: (core, { persisted, device, syncDeviceKeys, rpName, userLabel }, nowMs) => {
      let json: string;
      try {
        json = machine.beginUnlocked(core, encodeForCore(persisted), device && JSON.stringify(device), syncDeviceKeys && JSON.stringify(syncDeviceKeys), JSON.stringify({ rpName, userLabel }), nowMs);
      } catch (error) {
        return coded(error);
      }
      return parse(json, isOptions);
    },
    register: (credentialId, output, nowMs) => step(isVerify, () => machine.register(credentialId, output, nowMs)),
    verify: (output, nowMs) => step(isPrfRecord, () => machine.verify(output, nowMs)),
    remainingMs: (nowMs) => machine.remainingMs(nowMs),
    reset: () => machine.reset(),
  };
}

/** Bind the enrollment operations to a loader. The loader runs once, on first use, and a module with the wrong ABI is refused. */
export function bindEnrollWasm(load: () => Promise<EnrollWasmBindings>): EnrollWasm {
  const ready = loadedBindings(load);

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

    async prfEnrollment() {
      const w = await ready();
      return steps(new w.PrfEnrollmentMachine());
    },
  };
}
