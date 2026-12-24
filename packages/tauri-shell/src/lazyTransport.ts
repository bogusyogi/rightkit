import { tauriTransport, type Invoke, type ShellTransport } from './index.js';

export interface LazyTransportOptions {
  /** The host's own `invoke`, for its own words outside Tauri (for example `createInvoke` of `@rightkit/tauri`). */
  invoke?: Invoke;
}

/**
 * `tauriTransport()` that is safe to build outside Tauri, for a module that wires its backends where it loads: nothing
 * is read until a call, and a call outside a Tauri webview rejects.
 */
export function lazyTauriTransport({ invoke }: LazyTransportOptions = {}): ShellTransport {
  return {
    invoke: invoke ?? (async <T>(command: string, args?: Record<string, unknown>) => tauriTransport().invoke<T>(command, args)),
    listen: async <T>(event: string, handler: (payload: T) => void) => tauriTransport().listen<T>(event, handler),
  };
}
