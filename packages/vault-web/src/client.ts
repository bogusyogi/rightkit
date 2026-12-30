// UI-thread side of the crypto worker. It holds a Worker handle and a table of waiting calls, and nothing else: no keys,
// no plaintext cache. `lock()` terminates the worker, which discards the wasm instance with its memory. The app passes
// the factory that creates the worker, so the bundler decides where the worker script comes from.
import type { CommandMap, CommandName, WorkerReady, WorkerReply, WorkerRequest } from "./protocol.js";

export class VaultCallError extends Error {
  /** The name of the field a `field_invalid` refused. */
  field?: string;

  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "VaultCallError";
  }
}

const PRF_SESSION: ReadonlySet<CommandName> = new Set<CommandName>(["prf_register", "prf_verify", "prf_abort"]);

/** The worker holds no open vault: it was locked, or it dropped the vault because another tab changed it (`stale`). */
export const isLockedError = (e: unknown): boolean => e instanceof VaultCallError && (e.code === "locked" || e.code === "stale");

/** The app's sentences for the worker refusals a person can act on. */
export interface VaultErrorCopy {
  readonly generic: string;
  /** `unlock_failed`. */
  readonly wrong: string;
  readonly kdfUnsupported: string;
  readonly memory: string;
  /** `unavailable` and `blocked`. */
  readonly storageBlocked: string;
  readonly locked: string;
  /** `stale_prf`: the stored passkey record no longer matches this vault. */
  readonly stalePrf?: string;
}

/** The sentence for an error from the worker. A code with no sentence here keeps the worker's own fixed message. */
export function describeVaultError(copy: VaultErrorCopy): (error: unknown) => string {
  return (error) => {
    if (!(error instanceof VaultCallError)) return copy.generic;
    switch (error.code) {
      case "unlock_failed": return copy.wrong;
      case "stale_prf": return copy.stalePrf ?? (error.message || copy.generic);
      case "kdf_unsupported": return copy.kdfUnsupported;
      case "memory": return copy.memory;
      case "unavailable": case "blocked": return copy.storageBlocked;
      case "locked": return copy.locked;
      default: return error.message || copy.generic;
    }
  };
}

/** Creates the dedicated worker that runs `startVaultWorker`. Called again after a lock. */
export type WorkerFactory = () => Worker;

interface Waiting {
  resolve(value: unknown): void;
  reject(error: Error): void;
}

export class VaultClient {
  private worker: Worker | undefined;
  private ready: Promise<Worker> | undefined;
  /** Rejects the start in progress, so a call awaiting it settles when the worker is torn down before it is ready. */
  private abortStart: ((error: Error) => void) | undefined;
  private seq = 0;
  private readonly waiting = new Map<number, Waiting>();

  constructor(private readonly createWorker: WorkerFactory) {}

  /** Start the worker if there is none. A lock followed by a call starts a fresh one with no memory of the last. */
  private start(): Promise<Worker> {
    this.ready ??= new Promise<Worker>((resolve, reject) => {
      this.abortStart = reject;
      const worker = this.createWorker();
      this.worker = worker;
      const onFirst = (event: MessageEvent<unknown>) => {
        const data = event.data as Partial<WorkerReady>;
        if (data.ready !== true) return;
        worker.removeEventListener("message", onFirst);
        worker.addEventListener("message", (e: MessageEvent<WorkerReply>) => this.onReply(e.data));
        this.abortStart = undefined;
        resolve(worker);
      };
      worker.addEventListener("message", onFirst);
      worker.addEventListener("error", () => {
        reject(new VaultCallError("unavailable", "The vault worker could not start in this browser."));
        this.teardown("unavailable", "The vault worker stopped.");
      });
    });
    return this.ready;
  }

  private onReply(reply: WorkerReply): void {
    const waiter = this.waiting.get(reply.seq);
    if (!waiter) return;
    this.waiting.delete(reply.seq);
    if (reply.ok) waiter.resolve(reply.result);
    else {
      const refused = new VaultCallError(reply.code, reply.message);
      if (reply.field !== undefined) refused.field = reply.field;
      waiter.reject(refused);
    }
  }

  /**
   * `secret` buffers (a PRF output) are transferred to the worker so the UI thread's buffer is detached, and any
   * remaining bytes are zeroed on every path.
   */
  async call<C extends CommandName>(
    command: C,
    params: CommandMap[C]["params"],
    secret: readonly Uint8Array[] = [],
  ): Promise<CommandMap[C]["result"]> {
    // These only continue or end the passkey steps a running worker holds: without one, the vault has locked.
    if (!this.ready && PRF_SESSION.has(command)) {
      for (const b of secret) b.fill(0);
      throw new VaultCallError("locked", "The vault locked.");
    }
    let worker: Worker;
    try {
      worker = await this.start();
    } catch (error) {
      for (const b of secret) b.fill(0);
      throw error;
    }
    const seq = ++this.seq;
    return new Promise((resolve, reject) => {
      this.waiting.set(seq, { resolve: resolve as (v: unknown) => void, reject });
      try {
        if (secret.length > 0) {
          worker.postMessage({ seq, command, params } satisfies WorkerRequest<C>, secret.map((b) => b.buffer as ArrayBuffer));
        } else {
          worker.postMessage({ seq, command, params } satisfies WorkerRequest<C>);
        }
      } catch (error) {
        this.waiting.delete(seq);
        reject(error instanceof Error ? error : new VaultCallError("internal", "The vault worker refused the message."));
      } finally {
        // A moved buffer is detached and empty, and filling it throws.
        for (const b of secret) if (b.byteLength > 0) b.fill(0);
      }
    });
  }

  private teardown(code: string, message: string): void {
    this.worker?.terminate();
    this.worker = undefined;
    this.ready = undefined;
    const abort = this.abortStart;
    this.abortStart = undefined;
    abort?.(new VaultCallError(code, message));
    const waiters = [...this.waiting.values()];
    this.waiting.clear();
    for (const w of waiters) w.reject(new VaultCallError(code, message));
  }

  /**
   * Lock: reject everything waiting and terminate the worker. Termination is the lock. Keys, the decrypted search
   * index and the wasm heap go with the thread; the next unlock starts from ciphertext.
   */
  lock(): void {
    this.teardown("locked", "The vault locked.");
  }

  get running(): boolean {
    return this.worker !== undefined;
  }
}
