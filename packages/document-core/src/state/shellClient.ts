import { createShell, tauriTransport, type Shell, type ShellTransport } from "@rightkit/tauri-shell";
import type { EventCallback } from "@tauri-apps/api/event";

/** Preserve the native event envelope & release both sides of the subscription on unlisten. */
async function listenNative<T>(event: string, callback: EventCallback<T>) {
  const { listen } = await import("@tauri-apps/api/event");
  return listen<T>(event, callback);
}

let shell: Shell | null = null;
let transport: ShellTransport | null = null;
export function nativeShellTransport(): ShellTransport {
  return transport ??= {
    ...tauriTransport(),
    listen<T>(event: string, handler: (payload: T) => void) {
      return listenNative<T>(event, ({ payload }) => handler(payload));
    },
  };
}

/** Resolve IPC on first use so browser entry points can import native clients. */
export async function invoke<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  return nativeShellTransport().invoke<T>(command, args);
}

/** RightKit license & update clients consume the full event envelope. */
export const nativeIpc = { invoke, listen: listenNative };

/** Shared native client for menu state, window actions & recovery. */
export function getShell(): Shell {
  shell ??= createShell(nativeShellTransport());
  return shell;
}
