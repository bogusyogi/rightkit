import { createShell, type AutostartStatus } from "@rightkit/tauri-shell";
import { invoke } from "../host/tauriHost.js";
import { listen } from "../host/tauriHost.js";

export type { AutostartStatus } from "@rightkit/tauri-shell";

function shell() {
  return createShell({
    invoke,
    listen: (event, handler) => listen(event, (message) => handler(message.payload as never)),
  });
}

export function getAutostart(): Promise<AutostartStatus> {
  return shell().autostart.get();
}

export function setAutostart(enabled: boolean): Promise<AutostartStatus> {
  return shell().autostart.set(enabled);
}

export function openLoginItemsSettings(): Promise<void> {
  return shell().autostart.openLoginItemsSettings();
}
