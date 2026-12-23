// A stand-in for the Tauri shell in a window's own checks, at the one place the window meets it: a command and its
// arguments. Importing this file installs it. The code under check looks for the shell when it loads, so import this
// file first and load that code after it (`await import(...)`). Never import it from shipped code.
type Handler = (args: Record<string, unknown>) => unknown;

const handlers = new Map<string, Handler>();

/** Every command the window called, in order. */
export const calls: { command: string; args: Record<string, unknown> }[] = [];

/** Answers `command` with `handler`. A command with no handler is rejected. */
export function answer(command: string, handler: Handler): void {
  handlers.set(command, handler);
}

const invoke = async (command: string, args: Record<string, unknown> = {}): Promise<unknown> => {
  calls.push({ command, args });
  const handler = handlers.get(command);
  if (!handler) throw new Error(`the window called a command this stub does not know: ${command}`);
  return handler(args);
};

Object.assign(globalThis, { window: Object.assign(globalThis, { __TAURI_INTERNALS__: { invoke } }) });
