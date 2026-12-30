// The native-messaging request client: one port to a native host, one request per call, each reply matched by its own id.
// The envelope, the correlation, the timeout and the signing order are the core's.
import { core, whenCore } from "./loader.js";
import type { RequestSigner } from "./signer.js";

// The part of a browser's native port this client uses. The browser's own port has this shape.
export interface HostPort {
  postMessage(message: unknown): void;
  onMessage: { addListener(listener: (message: unknown) => void): void };
  onDisconnect: { addListener(listener: () => void): void };
}

export interface HostClientOptions {
  // Opens the port. A throw here is a refusal with the code host_unavailable.
  connect: () => HostPort;
  // The protocol version both sides speak.
  protocol: number;
  // How long one request may wait for its reply.
  timeoutMs: number;
  // Runs after the port closed and every waiting request has been refused.
  onLost: () => void;
  // Signs every request but `hello` and `pair`. Without it they all go as they are, which a pairing host refuses.
  signer?: RequestSigner;
}

export class HostClient {
  readonly #host: (use: (host: core.Host) => void, failed?: (error: unknown) => void) => void;

  constructor(options: HostClientOptions) {
    this.#host = whenCore(() => new core.Host(options));
  }

  // One request. `timeoutMs` is for the one request that waits on the person, a device unlock.
  call(method: string, params: Record<string, unknown>, timeoutMs?: number): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
      this.#host((host) => void host.call(method, params, timeoutMs).then(resolve, reject), reject);
    });
  }
}
