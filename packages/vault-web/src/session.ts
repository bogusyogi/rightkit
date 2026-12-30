// The session of a browser vault: which of the five phases the page is in and what a lock does, in which order. The app owns the screens, the idle time, the channel name
// and every sentence.

import { startAutoLock, type AutoLock, type LockGuardLike } from "./auto-lock.js";
import { VaultCallError, isLockedError, type VaultClient } from "./client.js";
import type { EnrollClient } from "./enroll/client.js";
import { createStore, type Observable } from "./observable.js";
import type { CommandMap, CommandName } from "./protocol.js";

export interface SessionState {
  readonly phase: "loading" | "unenrolled" | "locked" | "unlocked" | "unsupported";
  readonly account: string | undefined;
  /** Why the vault locked, as the caller of `lock` worded it. */
  readonly notice: string;
}

export type SessionPhase = SessionState["phase"];

export interface VaultSessionOptions {
  readonly client: Pick<VaultClient, "call" | "lock">;
  /** `new LockGuard()` from the app's wasm package: when this tab locks is its rule. */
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
  const { client, enroll } = options;
  const store = createStore<SessionState>({ phase: "loading", account: undefined, notice: "" });
  let auto: AutoLock | undefined;
  // An `unlock` or `enroll` call sent and not yet answered by `opened`, a refusal or a lock: the worker may already hold keys.
  let opening: object | undefined;
  // Counts the locks, so an unlock can tell that one ran while it waited.
  let locks = 0;

  // An unlock or enroll under way counts too: the lock rules apply from the moment keys exist.
  const isUnlocked = (): boolean => store.getState().phase === "unlocked" || opening !== undefined;

  const lockLocal = (reason = ""): void => {
    if (!isUnlocked()) return;
    opening = undefined;
    locks += 1;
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
    store.set({ phase: "locked", account: undefined, notice: reason });
  };

  const call = async <C extends CommandName>(
    command: C,
    params: CommandMap[C]["params"],
    secret?: readonly Uint8Array[],
  ): Promise<CommandMap[C]["result"]> => {
    // A background sync is not the person: counting it would hold an idle vault open for ever.
    if (command !== "sync.pass") auto?.touch();
    const attempt = command === "unlock" || command === "unlock_prf" || command === "enroll" ? {} : undefined;
    if (attempt) {
      opening = attempt;
      auto?.keysHeld();
    }
    try {
      const result = await (secret && secret.length > 0 ? client.call(command, params, secret) : client.call(command, params));
      // Sign-up says when it has opened a new vault: the lock rules apply from here.
      if (command === "signup" && (result as CommandMap["signup"]["result"]).view.keysHeld) {
        opening ??= {};
        auto?.keysHeld();
      }
      return result;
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
    // Ask the browser not to evict the ciphertext (audit S18). A refusal changes nothing the vault can act on.
    void globalThis.navigator?.storage?.persist?.().catch(() => false);
    auto?.keysHeld();
    store.set({ phase: "unlocked", account, notice: "" });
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
      const before = locks;
      const status = await call("unlock", { password });
      if (locks !== before) throw new VaultCallError("locked", "The vault locked.");
      opened(status.account);
    },
    async unlockPrf(output) {
      const before = locks;
      let status: { readonly account?: string };
      try {
        status = await call("unlock_prf", { output }, [output]);
      } finally {
        if (output.byteLength > 0) output.fill(0);
      }
      if (locks !== before) throw new VaultCallError("locked", "The vault locked.");
      opened(status.account);
    },
    start() {
      const first = (phase: SessionPhase): void => {
        if (store.getState().phase === "loading") store.set({ phase });
      };
      if (!(options.supported ?? browserSupportsVault)()) first("unsupported");
      else {
        client.call("status", {}).then(
          (s) => first(s.hasVault ? "locked" : "unenrolled"),
          () => first("unsupported"),
        );
      }
      // Locks: idle, resume, page hide, back-forward restore, and the other tabs.
      const started = (options.autoLock ?? startAutoLock)({
        guard: options.guard,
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
