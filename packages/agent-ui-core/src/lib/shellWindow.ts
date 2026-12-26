import { createShell, type WindowAction } from "@rightkit/tauri-shell";
import { invoke } from "../host/tauriHost.js";
import { listen } from "../host/tauriHost.js";

/**
 * Window commands through RightKit's typed shell client (`createShell().window`) over the
 * app's own Tauri `invoke`/`listen`, so every caller shares one transport. Rejects when there is
 * no native window (browser preview); callers decide whether that matters.
 */
export function shellWindowAction(action: WindowAction): Promise<void> {
  const shell = createShell({
    invoke,
    listen: (event, handler) => listen(event, (message) => handler(message.payload as never)),
  });
  return shell.window.do(action);
}

/** A window action whose failure, including a missing native window (browser preview), is ignored. */
export async function shellWindowActionQuietly(action: WindowAction): Promise<void> {
  try {
    await shellWindowAction(action);
  } catch {
    // No native window to act on.
  }
}

/** Close the native window; a missing native window (browser preview) is ignored. */
export function closeShellWindowQuietly(): Promise<void> {
  return shellWindowActionQuietly("close");
}

/** Caption-button handlers for a host's own title bar. */
export const quietWindowControls = {
  minimize: () => shellWindowActionQuietly("minimize"),
  toggleMaximize: () => shellWindowActionQuietly("toggle-maximize"),
  close: closeShellWindowQuietly,
};

/** Caption-button handlers for a window that may only be closed, such as a first-run window. */
export const closeOnlyWindowControls = {
  minimize: async () => {},
  toggleMaximize: async () => {},
  close: closeShellWindowQuietly,
};
