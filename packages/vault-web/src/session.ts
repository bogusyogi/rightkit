// The session state machine of a browser vault: which of the five phases the page is in, what a lock does and in which
// order, and what an unlock must finish before the vault opens. The app owns the screens, the idle time, the channel name
// and every sentence.

import { DEFAULT_AUTO_LOCK_MS, startAutoLock, type AutoLock } from "./auto-lock.js";
import { VaultCallError, isLockedError, type VaultClient } from "./client.js";
import type { EnrollClient } from "./enroll/client.js";
import { createStore, type Observable } from "./observable.js";
import type { CommandMap, CommandName } from "./protocol.js";

export type SessionPhase = "loading" | "unenrolled" | "locked" | "unlocked" | "unsupported";

export interface SessionState {
  readonly phase: SessionPhase;
  readonly account: string | undefined;
  /** Why the vault locked, as the caller of `lock` worded it. */
  readonly notice: string;
  /** The vault worker unlocked, but a recovery begun earlier must be finished before the vault opens. */
  readonly resume: { readonly account: string | undefined } | undefined;
  /** True when this browser holds a locked, empty, unsynced local vault with no passkey unlock on this device. */
  readonly canResetEmptyVault: boolean;
}

export interface VaultSessionOptions {
  readonly client: Pick<VaultClient, "call" | "lock">;
  /** Idle auto-lock timeout in ms. Defaults to `DEFAULT_AUTO_LOCK_MS` (5 minutes). */
  readonly idleMs?: number;
  readonly checkEveryMs?: number;
  readonly channel: string;
  readonly idleReason: string;
  /** End the exposure of anything shown or copied. Runs before the worker is terminated. */
  readonly beforeLock?: () => unknown;
  /** Runs on every lock, after the vault worker is terminated: end whatever else holds a session, such as the enroll worker. */
  readonly onLock?: () => unknown;
  /** The recovery that can be left unfinished across a restart. `end` closes its worker, once finished or on a lock. */
  readonly recovery?: { pending(): Promise<{ readonly pending: boolean }>; end(): void };
  /**
   * The enroll client, when the app has one. Every lock stops its worker, which ends any passkey or pairing session, and
   * it is the `recovery` unless one is given.
   */
  readonly enroll?: Pick<EnrollClient, "call" | "stop">;
  /** Whether this browser can hold a vault. Defaults to workers, IndexedDB and WebCrypto being present. */
  readonly supported?: () => boolean;
  readonly autoLock?: typeof startAutoLock;
}

export interface VaultSession extends Observable<SessionState> {
  /** One worker command. It counts as activity, and a `locked` answer locks this page. */
  readonly call: <C extends CommandName>(
    command: C,
    params: CommandMap[C]["params"],
    secret?: readonly Uint8Array[],
  ) => Promise<CommandMap[C]["result"]>;
  /** Mark the vault unlocked after a successful `unlock` or `enroll` call. */
  readonly opened: (account: string | undefined) => void;
  /** The vault worker unlocked behind an unfinished recovery: keep the vault closed until `resumed`, with every lock in force. */
  readonly hold: (account: string | undefined) => void;
  /** Lock this tab and tell the other tabs to lock too. */
  readonly lock: (reason?: string) => void;
  /** Unlock, then open the vault, or hold it in `resume` while a recovery is unfinished. The Secret Key is trimmed. */
  readonly unlock: (password: string, secretKey?: string) => Promise<void>;
  /** Unlock with a passkey PRF output, then open or hold for unfinished recovery. Zeroes `output` on every path. */
  readonly unlockPrf: (output: Uint8Array) => Promise<void>;
  /** The held recovery is finished: end its worker and open the vault. Does nothing when none is held. */
  readonly resumed: () => void;
  /** Erase an empty, unsynced local vault when locked with no passkey on this device, returning to `unenrolled`. */
  readonly resetEmptyVault: () => Promise<boolean>;
  /** Read the first phase and start the automatic locks. Returns the function that removes them. */
  readonly start: () => () => void;
}

/** The unlock was refused only because this browser holds no Secret Key. */
export const needsSecretKey = (error: unknown): boolean => error instanceof VaultCallError && error.code === "secret_key_needed";

const browserSupportsVault = (): boolean =>
  typeof Worker !== "undefined" && typeof indexedDB !== "undefined" && !!globalThis.crypto?.subtle;

export function createVaultSession(options: VaultSessionOptions): VaultSession {
  const { client, enroll } = options;
  const recovery = options.recovery ?? (enroll && { pending: () => enroll.call("recovery_pending", {}), end: () => enroll.stop() });
  const store = createStore<SessionState>({ phase: "loading", account: undefined, notice: "", resume: undefined, canResetEmptyVault: false });
  let auto: AutoLock | undefined;
  // An `unlock` call sent and not yet answered by `opened`, `hold`, a refusal or a lock: the worker may already hold keys.
  let opening: object | undefined;
  // Counts the locks, so an unlock can tell that one ran while it waited.
  let locks = 0;

  // An unlock under way and a held recovery count too. `enroll` does not: it shows the only copy of a new Secret Key, and a
  // lock there would lose it.
  const isUnlocked = (): boolean => {
    const { phase, resume } = store.getState();
    return phase === "unlocked" || resume !== undefined || opening !== undefined;
  };

  const lockLocal = (reason = ""): void => {
    if (!isUnlocked()) return;
    const recovering = store.getState().resume !== undefined || opening !== undefined;
    opening = undefined;
    locks += 1;
    // Order matters: end the reveal and clipboard exposure, then terminate the worker (which discards keys and index).
    try {
      void options.beforeLock?.();
    } catch {
      // Nothing may keep the worker alive.
    }
    client.lock();
    if (recovering) recovery?.end();
    try {
      enroll?.stop();
    } catch {
      // The same: the lock goes on.
    }
    try {
      void options.onLock?.();
    } catch {
      // The page still has to show the locked phase.
    }
    store.set({ phase: "locked", account: undefined, notice: reason, resume: undefined, canResetEmptyVault: false });
  };

  const call = async <C extends CommandName>(
    command: C,
    params: CommandMap[C]["params"],
    secret?: readonly Uint8Array[],
  ): Promise<CommandMap[C]["result"]> => {
    auto?.touch();
    const attempt = command === "unlock" || command === "unlock_prf" ? {} : undefined;
    if (attempt) opening = attempt;
    try {
      return await (secret && secret.length > 0 ? client.call(command, params, secret) : client.call(command, params));
    } catch (error) {
      if (attempt && opening === attempt) {
        opening = undefined;
        // A refusal can come after the worker took the keys (a storage fault), or end an overlapping unlock's wait. With no
        // open or held vault to keep, the worker goes, so no unlocked worker is left outside the automatic locks.
        if (!isUnlocked()) {
          locks += 1;
          client.lock();
        }
      }
      // The person did not lock it, so say why.
      if (isLockedError(error)) lockLocal(error instanceof VaultCallError && error.code === "stale" ? error.message : "");
      throw error;
    }
  };

  const opened = (account: string | undefined): void => {
    opening = undefined;
    auto?.touch();
    store.set({ phase: "unlocked", account, notice: "", resume: undefined, canResetEmptyVault: false });
  };

  const hold = (account: string | undefined): void => {
    opening = undefined;
    auto?.touch();
    store.set({ resume: { account }, canResetEmptyVault: false });
  };

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    call,
    opened,
    hold,
    lock(reason = "") {
      if (auto) auto.lockEverywhere(reason);
      else lockLocal(reason);
    },
    async unlock(password, secretKey) {
      const before = locks;
      const status = await call("unlock", secretKey === undefined ? { password } : { password, secretKey: secretKey.trim() });
      // A recovery begun before a restart is finished first: its new code is shown until saved.
      let held = false;
      try {
        held = recovery ? (await recovery.pending()).pending : false;
      } catch (error) {
        if (locks === before) lockLocal();
        throw error;
      }
      if (locks !== before) throw new VaultCallError("locked", "The vault locked.");
      if (held) hold(status.account);
      else opened(status.account);
    },
    async unlockPrf(output) {
      const before = locks;
      let status: { readonly account?: string };
      try {
        status = await call("unlock_prf", { output }, [output]);
      } finally {
        output.fill(0);
      }
      let held = false;
      try {
        held = recovery ? (await recovery.pending()).pending : false;
      } catch (error) {
        if (locks === before) lockLocal();
        throw error;
      }
      if (locks !== before) throw new VaultCallError("locked", "The vault locked.");
      if (held) hold(status.account);
      else opened(status.account);
    },
    resumed() {
      const { resume } = store.getState();
      if (!resume) return;
      recovery?.end();
      opened(resume.account);
    },
    async resetEmptyVault() {
      if (isUnlocked()) return false;
      const res = await call("reset_empty_vault", {});
      if (!res.reset) {
        if (store.getState().phase === "locked") {
          store.set({ canResetEmptyVault: false });
        }
        return false;
      }
      client.lock();
      try {
        enroll?.stop();
      } catch {
        // Best-effort cleanup of enroll worker.
      }
      store.set({ phase: "unenrolled", account: undefined, notice: "", resume: undefined, canResetEmptyVault: false });
      return true;
    },
    start() {
      const first = (phase: SessionPhase, canResetEmptyVault = false): void => {
        if (store.getState().phase === "loading") store.set({ phase, canResetEmptyVault });
      };
      if (!(options.supported ?? browserSupportsVault)()) first("unsupported", false);
      else {
        client.call("status", {}).then(
          (s) => first(s.hasVault ? "locked" : "unenrolled", s.hasVault && s.canResetEmptyVault === true),
          () => first("unsupported", false),
        );
      }
      // Locks: idle, resume, page hide, back-forward restore, and the other tabs.
      const started = (options.autoLock ?? startAutoLock)({
        idleMs: options.idleMs ?? DEFAULT_AUTO_LOCK_MS,
        ...(options.checkEveryMs === undefined ? {} : { checkEveryMs: options.checkEveryMs }),
        channel: options.channel,
        isUnlocked,
        lockHere: lockLocal,
        idleReason: options.idleReason,
      });
      auto = started;
      return () => {
        started.dispose();
        if (auto === started) auto = undefined;
      };
    },
  };
}
