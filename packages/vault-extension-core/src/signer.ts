// The extension's half of the pairing with the desktop app (contract C7). The core has the browser make a key pair that
// cannot be exported, keeps it and its counter in IndexedDB, and signs each request with a counter higher than the last.
import { core, whenCore } from "./loader.js";

// What a signed request travels as.
export interface SignedRequest {
  key: string;
  body: string;
  signature: string;
}

export interface RequestSigner {
  publicKey(): Promise<string>;
  sign(method: string, params: Record<string, unknown>): Promise<SignedRequest>;
}

export interface SignerRecord {
  keys: CryptoKeyPair;
  counter: number;
}

// Another place to keep the key and its counter, for a test. Without one the core keeps them in the browser's database.
export interface SignerStore {
  load(): Promise<SignerRecord | undefined>;
  save(record: SignerRecord): Promise<void>;
}

export function webCryptoSigner(store?: SignerStore): RequestSigner {
  const signer = whenCore(() => new core.Signer(store));
  const ask = <T>(work: (ready: core.Signer) => Promise<unknown>): Promise<T> =>
    new Promise((resolve, reject) => signer((ready) => void work(ready).then((value) => resolve(value as T), reject), reject));
  return {
    publicKey: () => ask((ready) => ready.public_key()),
    sign: (method, params) => ask((ready) => ready.sign(method, params)),
  };
}
