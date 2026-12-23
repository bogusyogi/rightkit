import { tauriWindowControls } from "@rightkit/tauri/window";

export { invoke } from "@tauri-apps/api/core";
export { listen, type UnlistenFn } from "@tauri-apps/api/event";
export async function getAppVersion(): Promise<string> {
  const { getVersion } = await import("@tauri-apps/api/app");
  return getVersion();
}

export async function closeCurrentWindow(): Promise<void> {
  await tauriWindowControls(async () => {
    const { getCurrentWindow } = await import("@tauri-apps/api/window");
    return getCurrentWindow();
  }).close();
}

export async function setBadgeCount(count: number | undefined): Promise<void> {
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().setBadgeCount(count);
}

export async function relaunchApp(): Promise<void> {
  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
}
