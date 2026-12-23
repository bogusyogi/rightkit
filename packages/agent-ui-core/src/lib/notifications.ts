import { setBadgeCount as setNativeBadgeCount } from "../host/tauriHost.js";
import { reportFailure } from "./failures.js";

async function tauriNotify(title: string, body: string): Promise<boolean> {
  try {
    const { createShell } = await import("@rightkit/tauri-shell");
    return (await createShell().notifications.post({ title, body })).delivered;
  } catch {
    reportFailure("tauri_notify_failed");
    return false;
  }
}

function webNotify(title: string, body: string): boolean {
  try {
    if (typeof Notification === "undefined") return false;
    if (Notification.permission === "granted") {
      new Notification(title, { body });
      return true;
    }
    if (Notification.permission !== "denied") {
      void Notification.requestPermission().then((perm) => {
        if (perm === "granted") new Notification(title, { body });
      });
      return false;
    }
    return false;
  } catch {
    reportFailure("web_notify_failed");
    return false;
  }
}

export function buildSessionDeepLink(sessionId: string): string {
  return `coderight://session/${encodeURIComponent(sessionId)}`;
}

export async function notifyOs(title: string, body: string, _deepLink?: string): Promise<void> {
  const sent = await tauriNotify(title, body);
  if (!sent) webNotify(title, body);
}

export function setBadgeCount(count: number): void {
  const n = Math.max(0, Math.floor(count));
  try {
    if (typeof document !== "undefined") {
      const base = document.title.replace(/^\s*\(\d+\)\s*/, "");
      document.title = n > 0 ? `(${n}) ${base}` : base;
    }
  } catch {
    reportFailure("badge_title_failed");
  }
  void (async () => {
    try {
      await setNativeBadgeCount(n || undefined);
    } catch {
      reportFailure("badge_native_failed");
    }
  })();
  try {
    if (typeof window !== "undefined") {
      (window as unknown as Record<string, unknown>).__coderight_badge = n;
    }
  } catch {
    reportFailure("badge_window_failed");
  }
}
