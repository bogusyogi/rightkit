// The session of a browser vault: phase transitions, lock-sequence tracking, and lock policy live in Rust
// (`LockGuard` in `rightkit-vault-wasm/src/lock.rs`); this file wires the UI store and worker termination to it.

import { startAutoLock, type AutoLock, type LockGuardLike } from "./auto-lock.js";
import { VaultCallError, isLockedError, type VaultClient } from "./client.js";
import type { EnrollClient } from "./enroll/client.js";
import { createStore, type Observable } from "./observable.js";
import type { CommandMap, CommandName } from "./protocol.js";

export interface SessionState {
  readonly phase: string;
  readonly account: string | undefined;
  /** Why the vault locked, as the caller of `lock` worded it. */
  readonly notice: string;
}

export interface VaultSessionOptions {
  readonly client: Pick<VaultClient, "call" | "lock">;
  /** `new LockGuard()` from the app's wasm package: owns lock rules and session phase transitions in Rust. */
  readonly guard: LockGuardLike;
  readonly checkEveryMs?: number;
  readonly channel: string;
  readonly idleReason: string;
  /** End the exposure of anything shown or copied. Runs before the worker is terminated. */
  readonly beforeLock?: () => unknown;
  /** Runs on every lock, after the vault worker is terminated: end whatever else holds a session, such as the enroll worker. */
  readonly onLock?: () => unknown;
  /** The enroll client, when the app has one. Every lock stops its worker, which ends any passkey session. */
  readonly enroll?: Pick<EnrollClient, "stop">;
  /** Whether this browser can hold a vault. Defaults to workers, WebAssembly and CSPRNG being present. */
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
  /** Lock this tab and tell the other tabs to lock too. */
  readonly lock: (reason?: string) => void;
  /** Unlock with the master password and open the vault. */
  readonly unlock: (password: string) => Promise<void>;
  /** Unlock with a passkey PRF output and open the vault. Zeroes `output` on every path. */
  readonly unlockPrf: (output: Uint8Array) => Promise<void>;
  /** Read the first phase and start the automatic locks. Returns the function that removes them. */
  readonly start: () => () => void;
}

const browserSupportsVault = (): boolean =>
  typeof Worker !== "undefined" && typeof WebAssembly !== "undefined" && typeof globalThis.crypto?.getRandomValues === "function";

export function createVaultSession(options: VaultSessionOptions): VaultSession {
  const { client, enroll, guard } = options;
  const store = createStore<SessionState>({ phase: guard.phase(), account: undefined, notice: "" });
  let auto: AutoLock | undefined;

  const isUnlocked = (): boolean => guard.isUnlocked();

  const lockLocal = (reason = ""): void => {
    if (!guard.isUnlocked()) return;
    const phase = guard.sessionEvent("lock");
    // Order matters: end the reveal and clipboard exposure, then terminate the worker (which discards keys and index).
    try {
      void options.beforeLock?.();
    } catch {
      // Nothing may keep the worker alive.
    }
    client.lock();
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
    store.set({ phase, account: undefined, notice: reason });
  };

  const call = async <C extends CommandName>(
    command: C,
    params: CommandMap[C]["params"],
    secret?: readonly Uint8Array[],
  ): Promise<CommandMap[C]["result"]> => {
    // A background sync is not the person: counting it would hold an idle vault open for ever.
    if (command !== "sync.pass") auto?.touch();
    const opening = command === "unlock" || command === "unlock_prf" || command === "enroll" || command === "restore_backup";
    const seqBefore = guard.lockSeq();
    if (opening) {
      guard.sessionEvent("begin_opening");
      auto?.keysHeld();
    }
    try {
      const result = await (secret && secret.length > 0 ? client.call(command, params, secret) : client.call(command, params));
      // Sign-up says when it has opened a new vault: the lock rules apply from here.
      if (command === "signup" && (result as CommandMap["signup"]["result"]).view.keysHeld) {
        if (!guard.isUnlocked()) guard.sessionEvent("begin_opening");
        auto?.keysHeld();
      }
      return result;
    } catch (error) {
      if (opening && guard.lockSeq() === seqBefore) {
        guard.sessionEvent("cancel_opening");
        // With no open or held vault to keep, the worker goes so no unlocked worker is left outside the automatic locks.
        if (!guard.isUnlocked()) {
          client.lock();
        }
      }
      // The person did not lock it, so say why.
      if (isLockedError(error)) lockLocal(error instanceof VaultCallError && error.code === "stale" ? error.message : "");
      throw error;
    }
  };

  const opened = (account: string | undefined): void => {
    const phase = guard.sessionEvent("opened");
    // Ask the browser not to evict the ciphertext (audit S18). A refusal changes nothing the vault can act on.
    void globalThis.navigator?.storage?.persist?.().catch(() => false);
    auto?.keysHeld();
    store.set({ phase, account, notice: "" });
  };

  return {
    getState: store.getState,
    subscribe: store.subscribe,
    call,
    opened,
    lock(reason = "") {
      if (auto) auto.lockEverywhere(reason);
      else lockLocal(reason);
    },
    async unlock(password) {
      const before = guard.lockSeq();
      const status = await call("unlock", { password });
      if (guard.lockSeq() !== before) throw new VaultCallError("locked", "The vault locked.");
      opened(status.account);
    },
    async unlockPrf(output) {
      const before = guard.lockSeq();
      let status: { readonly account?: string };
      try {
        status = await call("unlock_prf", { output }, [output]);
      } finally {
        if (output.byteLength > 0) output.fill(0);
      }
      if (guard.lockSeq() !== before) throw new VaultCallError("locked", "The vault locked.");
      opened(status.account);
    },
    start() {
      const apply = (event: string): void => {
        const phase = guard.sessionEvent(event);
        if (store.getState().phase !== phase) store.set({ phase });
      };
      if (!(options.supported ?? browserSupportsVault)()) apply("unsupported");
      else {
        client.call("status", {}).then(
          (s) => apply(s.hasVault ? "status_locked" : "status_unenrolled"),
          () => apply("unsupported"),
        );
      }
      // Locks: idle, resume, page hide, back-forward restore, and the other tabs.
      const started = (options.autoLock ?? startAutoLock)({
        guard,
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
