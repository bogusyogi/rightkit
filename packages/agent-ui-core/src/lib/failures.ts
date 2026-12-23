import { logs } from "./logs.js";

const reported = new Set<string>();

export function reportFailure(code: string, kind = "ignored"): void {
  if (reported.has(code)) return;
  reported.add(code);
  logs.warn("renderer_failure", { surface: "renderer", kind, code });
}

export function writeStored(key: string, value: string): boolean {
  try {
    localStorage.setItem(key, value);
    return true;
  } catch {
    reportFailure(`storage_write:${key}`, "storage");
    return false;
  }
}

export function removeStored(key: string): boolean {
  try {
    localStorage.removeItem(key);
    return true;
  } catch {
    reportFailure(`storage_remove:${key}`, "storage");
    return false;
  }
}
