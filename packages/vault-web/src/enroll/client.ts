// UI-thread handle on the enrollment worker. It holds a Worker and a table of waiting calls and nothing else. The worker is
// started on first use and terminated by `stop()`, which the app calls when a flow ends, when the page is hidden and on any
// lock, so no pairing or recovery session outlives the screen that owns it. The app passes the factory that creates the
// worker, so the bundler decides where the script comes from.
import type { EnrollCopy } from "./errors.js";
import type { EnrollCommandMap, EnrollCommandName, EnrollReady, EnrollReply, EnrollRequest } from "./protocol.js";

export class EnrollCallError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "EnrollCallError";
  }
}

export interface EnrollClientOptions {
  /** Creates the dedicated worker that runs `startEnrollWorker`. Called again after a `stop`. */
  readonly createWorker: () => Worker;
  /** The wording for the two failures this side reports itself. */
  readonly copy: Pick<EnrollCopy, "codes" | "workerUnavailable">;
  /** Whose `pagehide` ends every session. Defaults to the window, when there is one. */
  readonly page?: { addEventListener(type: "pagehide", listener: () => void): void };
}

/** These only continue or end the passkey session a running worker holds, so none of them starts a worker. */
const PRF_SESSION: ReadonlySet<EnrollCommandName> = new Set<EnrollCommandName>(["prf_register", "prf_verify", "prf_abort"]);

interface Waiting {
  resolve(value: unknown): void;
  reject(error: Error): void;
}

export class EnrollClient {
  private worker: Worker | undefined;
  private ready: Promise<Worker> | undefined;
  /** Rejects the start in progress, so a call awaiting it settles when the worker is stopped before it is ready. */
  private abortStart: ((error: Error) => void) | undefined;
  private seq = 0;
  private readonly waiting = new Map<number, Waiting>();

  constructor(private readonly options: EnrollClientOptions) {
    // A hidden or unloaded page ends every pairing, recovery and passkey session. They are short and restartable.
    const page = options.page ?? (typeof window !== "undefined" ? window : undefined);
    page?.addEventListener("pagehide", () => this.stop());
  }

  private start(): Promise<Worker> {
    this.ready ??= new Promise<Worker>((resolve, reject) => {
      this.abortStart = reject;
      const worker = this.options.createWorker();
      this.worker = worker;
      const onFirst = (event: MessageEvent<unknown>) => {
        if ((event.data as Partial<EnrollReady>).enrollReady !== true) return;
        worker.removeEventListener("message", onFirst);
        worker.addEventListener("message", (e: MessageEvent<EnrollReply>) => this.onReply(e.data));
        this.abortStart = undefined;
        resolve(worker);
      };
      worker.addEventListener("message", onFirst);
      worker.addEventListener("error", () => {
        reject(new EnrollCallError("unavailable", this.options.copy.workerUnavailable));
        this.stop();
      });
    });
    return this.ready;
  }

  private onReply(reply: EnrollReply): void {
    const waiter = this.waiting.get(reply.seq);
    if (!waiter) return;
    this.waiting.delete(reply.seq);
    if (reply.ok) waiter.resolve(reply.result);
    else waiter.reject(new EnrollCallError(reply.code, reply.message));
  }

  /**
   * `secret` buffers (a PRF output) are posted by transfer, so the worker gets the only copy and this side's is detached,
   * then any buffer that is still ours is zeroed. A JavaScript string cannot be wiped; passwords are best effort.
   * A command that only continues or ends a passkey session is refused as `cancelled` when no worker is running.
   */
  async call<C extends EnrollCommandName>(command: C, params: EnrollCommandMap[C]["params"], secret: readonly Uint8Array[] = []): Promise<EnrollCommandMap[C]["result"]> {
    if (!this.ready && PRF_SESSION.has(command)) {
      for (const b of secret) b.fill(0);
      throw new EnrollCallError("cancelled", this.options.copy.codes.cancelled);
    }
    const worker = await this.start();
    const seq = ++this.seq;
    return new Promise((resolve, reject) => {
      this.waiting.set(seq, { resolve: resolve as (v: unknown) => void, reject });
      worker.postMessage({ seq, command, params } satisfies EnrollRequest<C>, secret.map((b) => b.buffer as ArrayBuffer));
      for (const b of secret) if (b.byteLength > 0) b.fill(0);
    });
  }

  /** Terminate: every session, key and pending call in the worker is gone. */
  stop(): void {
    this.worker?.terminate();
    this.worker = undefined;
    this.ready = undefined;
    const abort = this.abortStart;
    this.abortStart = undefined;
    abort?.(new EnrollCallError("cancelled", this.options.copy.codes.cancelled));
    const waiters = [...this.waiting.values()];
    this.waiting.clear();
    for (const w of waiters) w.reject(new EnrollCallError("cancelled", this.options.copy.codes.cancelled));
  }
}
