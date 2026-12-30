// Remembered-browser passkey (WebAuthn PRF) unlock controller for the unlock screen. Checks whether passkey unlock is
// wired, supported by this browser and enrolled for the stored vault; runs the WebAuthn PRF assertion and hands the
// 32-byte output straight to `session.unlockPrf`, zeroing it on every path. When PRF is unsupported, cancelled or stale,
// the master password unlock form stays ready as an honest fallback. The app owns the markup and every sentence.
import { createStore, type Observable } from "../observable.js";
import type { VaultSession } from "../session.js";
import type { EnrollClient } from "./client.js";
import { assertPrf, webauthnAvailable } from "./webauthn.js";

export interface PrfUnlockState {
  /** True only when this build has `unlock_prf`, the browser supports WebAuthn, and a passkey record is stored. */
  readonly available: boolean;
  /** True while the WebAuthn ceremony or worker unlock is in flight. */
  readonly busy: boolean;
  /** Readable error when a passkey unlock attempt failed, was cancelled or is stale; empty otherwise. */
  readonly error: string;
}

export interface PrfUnlockOptions {
  readonly client: Pick<EnrollClient, "call">;
  readonly session: Pick<VaultSession, "unlockPrf">;
  /** Whether the app's vault worker wires `unlock_prf`. While false, passkey unlock is never offered. */
  readonly wired: boolean;
  /** App wording for any worker or enrollment error. */
  readonly describe: (error: unknown) => string;
  /** Wording when the browser or authenticator does not support PRF unlock. */
  readonly unsupportedMessage: string;
  /** Wording when the stored passkey record no longer opens this vault (`stale_prf`). */
  readonly staleMessage: string;
  readonly webauthn?: () => boolean;
  readonly assert?: typeof assertPrf;
}

export interface PrfUnlock extends Observable<PrfUnlockState> {
  /** Read whether a passkey record is stored for this browser. Returns the cleanup function. */
  readonly watch: () => () => void;
  /** Run one passkey PRF assertion and unlock the vault worker. Zeroes the PRF output on every path. */
  readonly unlock: () => Promise<void>;
}

interface StoredChallenge {
  readonly credentialId: string;
  readonly prfSalt: string;
}

const codeOf = (error: unknown): string | undefined => {
  const code = (error as { code?: unknown } | null | undefined)?.code;
  return typeof code === "string" ? code : undefined;
};

export function createPrfUnlock(options: PrfUnlockOptions): PrfUnlock {
  const { client, session, assert = assertPrf } = options;
  const supported = options.wired && (options.webauthn ?? webauthnAvailable)();
  const store = createStore<PrfUnlockState>({ available: false, busy: false, error: "" });
  let record: StoredChallenge | undefined;

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    watch() {
      if (!supported) return () => undefined;
      let live = true;
      client.call("status", {}).then(
        (status) => {
          if (!live) return;
          if (!status.revoked && status.hasVault && status.prf.present && status.prf.credentialId && status.prf.prfSalt) {
            record = { credentialId: status.prf.credentialId, prfSalt: status.prf.prfSalt };
            store.set({ available: true });
          } else {
            record = undefined;
            store.set({ available: false });
          }
        },
        () => {
          if (!live) return;
          record = undefined;
          store.set({ available: false });
        },
      );
      return () => {
        live = false;
      };
    },
    async unlock() {
      const current = record;
      if (!supported || !current || store.getState().busy) return;
      store.set({ busy: true, error: "" });
      let output: Uint8Array | undefined;
      try {
        output = await assert(current.credentialId, current.prfSalt);
        await session.unlockPrf(output);
      } catch (error) {
        const code = codeOf(error);
        if (code === "unsupported") {
          store.set({ error: options.unsupportedMessage });
        } else if (code === "stale_prf") {
          record = undefined;
          store.set({ available: false, error: options.staleMessage });
        } else {
          store.set({ error: options.describe(error) });
        }
      } finally {
        if (output !== undefined && output.byteLength > 0) output.fill(0);
        store.set({ busy: false });
      }
    },
  };
}
