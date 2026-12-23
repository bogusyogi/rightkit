import type { Invoke } from './client.js';

type Internals = { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };

export interface InvokeOptions {
  /** The error for a command asked outside a Tauri webview. */
  unavailable?: (command: string) => string;
}

/**
 * `invoke` behind a shell guard: outside a Tauri webview it rejects with words that name the command, rather than failing
 * inside Tauri's own code.
 */
export function createInvoke({ unavailable = (command) => `"${command}" needs the Tauri shell` }: InvokeOptions = {}): Invoke {
  return async <T>(command: string, args?: Record<string, unknown>): Promise<T> => {
    const internals = (globalThis as unknown as { __TAURI_INTERNALS__?: Internals }).__TAURI_INTERNALS__;
    if (!internals) throw new Error(unavailable(command));
    return internals.invoke<T>(command, args);
  };
}
