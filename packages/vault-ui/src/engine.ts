/**
 * The typed door to a vault engine. The app supplies the transport (for a Tauri shell, one `invoke` of its engine
 * command); this module turns the engine's `code: message` refusals into `EngineError`s and names no command itself
 * beyond the ones each client declares.
 */

/** A call to the engine. `C` is the set of command names the caller allows; `input` is the JSON object the engine reads. */
export type EngineCall<C extends string = string> = <T>(cmd: C, input?: Record<string, unknown>) => Promise<T>;

/** The host's transport: sends one command and its input, and resolves with the engine's reply as JSON. */
export type EngineTransport<C extends string = string> = (cmd: C, input: Record<string, unknown>) => Promise<unknown>;

/** An engine refusal. `code` is the engine's own (`locked`, `unlock_failed`, `pairing_burned`, ...). The message never carries a secret or the request. */
export class EngineError extends Error {
  constructor(readonly code: string, message: string) {
    super(message);
    this.name = "EngineError";
  }
}

/** The engine formats a refusal as `code: message`; anything else is code `engine`. */
export function toEngineError(thrown: unknown): EngineError {
  if (thrown instanceof EngineError) return thrown;
  const text = thrown instanceof Error ? thrown.message : String(thrown);
  const code = /^([a-z_]+): /.exec(text)?.[1] ?? "engine";
  return new EngineError(code, text);
}

/** An engine refusal reads `code: words`. People see the words; the code stays on the error for callers that match it. */
export const errorText = (e: unknown): string => {
  const words = (e instanceof Error ? e.message : String(e)).replace(/^[a-z_]+: /, "");
  return words.charAt(0).toUpperCase() + words.slice(1);
};

/** True when the engine refused because the vault is locked. */
export const isLocked = (e: unknown): boolean => e instanceof EngineError && e.code === "locked";

/** The refusal of recovery and joining while a browser extension is still unlocked. */
export const EXTENSION_OPEN = "extension_open";
export const isExtensionOpen = (e: unknown): boolean => e instanceof EngineError && e.code === EXTENSION_OPEN;

/** A host shell that carries engine calls, such as the one `@rightkit/tauri-shell` makes. */
export interface EngineShell {
  engine: { call: (method: string, params?: unknown) => Promise<unknown> };
}

/** The transport over a shell. Without one (a plain browser page) every call is refused with the app's words, `missing`. */
export const shellTransport = <C extends string = string>(shell: EngineShell | undefined, missing: string): EngineTransport<C> =>
  async (cmd, input) => {
    if (!shell) throw new Error(missing);
    return shell.engine.call(cmd, input);
  };

/** Builds the typed call from a host transport. Nothing is logged here: inputs and results may hold secrets. */
export function createEngineCall<C extends string = string>(transport: EngineTransport<C>): EngineCall<C> {
  return async <T>(cmd: C, input: Record<string, unknown> = {}): Promise<T> => {
    try {
      return (await transport(cmd, input)) as T;
    } catch (e) {
      throw toEngineError(e);
    }
  };
}
