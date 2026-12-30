/**
 * Generator calls that are not passwords: passphrases and user names, and the list of values the owner chose to keep.
 * The engine makes every value. A kept value is listed without its content; `reveal` answers one value on request.
 */
import type { EngineCall } from "./engine.js";

/** The commands of the generator client. */
export type GeneratorCommand = "vault.generate.passphrase" | "vault.generate.pin" | "vault.generate.username";

/** The commands of the kept-values client. */
export type KeptCommand = "vault.generated.clear" | "vault.generated.forget" | "vault.generated.keep" | "vault.generated.list" | "vault.generated.reveal";

export type GeneratedKind = "password" | "passphrase" | "username";
export type GeneratorMode = GeneratedKind | "pin";

export interface PinOptions {
  /** Digits, 4 to 12. The engine uses 6 when omitted. */
  length?: number;
}

/** A kept value without its content. `length` is in characters. `at` is Unix seconds. */
export interface KeptValue {
  id: string;
  kind: GeneratedKind;
  at: number;
  length: number;
}

export interface PassphraseOptions {
  /** Words, 3 to 12. The engine uses 6 when omitted. */
  words?: number;
  /** Placed between words. At most 4 printable ASCII characters; may be empty. */
  separator?: string;
  capitalize?: boolean;
  /** Append one random digit after the last word. */
  number?: boolean;
}

export interface PassphraseResult {
  value: string;
  entropy_bits: number;
}

export type UsernameStyle = "words" | "random";

export function createGeneratorClient(call: EngineCall<GeneratorCommand>) {
  return {
    passphrase: (options: PassphraseOptions) => call<PassphraseResult>("vault.generate.passphrase", { ...options }),
    pin: async (options: PinOptions = {}): Promise<string> => (await call<{ value: string }>("vault.generate.pin", { ...options })).value,
    username: async (style: UsernameStyle): Promise<string> => (await call<{ value: string }>("vault.generate.username", { style })).value,
  };
}

export function createKeptClient(call: EngineCall<KeptCommand>) {
  return {
    list: async (): Promise<KeptValue[]> => (await call<{ values: KeptValue[] }>("vault.generated.list")).values,
    /** Keeps a value the engine just made. The value is sent once and the engine keeps it. */
    keep: async (kind: GeneratedKind, value: string): Promise<string> => (await call<{ id: string }>("vault.generated.keep", { kind, value })).id,
    /** One kept value, on a deliberate user action. The caller shows it briefly and drops it. */
    reveal: async (id: string): Promise<string> => (await call<{ value: string }>("vault.generated.reveal", { id })).value,
    forget: (id: string) => call<{ forgotten: boolean }>("vault.generated.forget", { id }),
    clear: () => call<{ cleared: boolean }>("vault.generated.clear"),
  };
}

export type GeneratorClient = ReturnType<typeof createGeneratorClient>;
export type KeptClient = ReturnType<typeof createKeptClient>;
