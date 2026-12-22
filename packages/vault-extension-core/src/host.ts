// The native-messaging request client: one port to a native host, one request per call, each reply matched by its own id.
// It calls no browser API itself. The app passes in how to open the port and what to do when the port closes. A request
// that gets no reply in time, a reply of another protocol version, or a closed port is a refusal, never a guess. Nothing
// is cached across calls.

import { Refusal } from "./refusal.js";

// The part of a browser's native port this client uses. The browser's own port has this shape.
export interface HostPort {
  postMessage(message: unknown): void;
  onMessage: { addListener(listener: (message: unknown) => void): void };
  onDisconnect: { addListener(listener: () => void): void };
}

export interface HostClientOptions {
  // Opens the port. A throw here is a refusal with the code host_unavailable.
  connect: () => HostPort;
  // The protocol version both sides speak. A message of another version is ignored.
  protocol: number;
  // How long one request may wait for its reply.
  timeoutMs: number;
  // Runs after the port closed and every waiting request has been refused.
  onLost: () => void;
}

interface Waiting {
  resolve: (result: Record<string, unknown>) => void;
  reject: (error: Refusal) => void;
  // Stops this request's timeout. Kept as a closure so no timer type has to be named.
  cancel: () => void;
}

// A random 128-bit request id, as lowercase hex.
function requestId(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export class HostClient {
  readonly #options: HostClientOptions;
  #port: HostPort | null = null;
  readonly #waiting = new Map<string, Waiting>();

  constructor(options: HostClientOptions) {
    this.#options = options;
  }

  // One request. Resolves with the host's result object; refuses with the host's error code, "timeout", or
  // "host_unavailable".
  call(method: string, params: Record<string, unknown>): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
      const id = requestId();
      const timer = setTimeout(() => {
        this.#waiting.delete(id);
        reject(new Refusal("timeout"));
      }, this.#options.timeoutMs);
      this.#waiting.set(id, { resolve, reject, cancel: () => clearTimeout(timer) });
      try {
        this.#connect().postMessage({ v: this.#options.protocol, id, method, params });
      } catch {
        this.#waiting.delete(id);
        clearTimeout(timer);
        reject(new Refusal("host_unavailable"));
      }
    });
  }

  #connect(): HostPort {
    if (this.#port !== null) return this.#port;
    const port = this.#options.connect();
    port.onMessage.addListener((message) => this.#onMessage(message));
    port.onDisconnect.addListener(() => {
      if (this.#port === port) this.#port = null;
      this.#failAll("host_unavailable");
      this.#options.onLost();
    });
    this.#port = port;
    return port;
  }

  #onMessage(message: unknown): void {
    if (typeof message !== "object" || message === null) return;
    const m = message as { v?: unknown; id?: unknown; ok?: unknown; result?: unknown; error?: { code?: unknown } };
    if (m.v !== this.#options.protocol || typeof m.id !== "string") return;
    const entry = this.#waiting.get(m.id);
    if (!entry) return; // stale or unsolicited: ignored
    this.#waiting.delete(m.id);
    entry.cancel();
    if (m.ok === true && typeof m.result === "object" && m.result !== null) {
      entry.resolve(m.result as Record<string, unknown>);
    } else {
      entry.reject(new Refusal(typeof m.error?.code === "string" ? m.error.code : "host_error"));
    }
  }

  #failAll(code: string): void {
    for (const [id, entry] of this.#waiting) {
      entry.cancel();
      this.#waiting.delete(id);
      entry.reject(new Refusal(code));
    }
  }
}
