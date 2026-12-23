import type { ToastKind } from "@rightkit/react-shell";
import { hostAppName } from "../appName.js";

export type StatusToastKind = Extract<ToastKind, "info" | "success" | "error">;

const STEADY_LABELS = new Set(["ready"]);

const FAILURE_KEYWORDS = ["failed", "unavailable", "error", "could not", "denied", "rejected"];

const SUCCESS_ALLOWLIST = [
  "session deleted",
  "settings saved",
  "session created",
];

export function classifyStatusForToast(message: string): StatusToastKind | null {
  const trimmed = message.trim();
  if (!trimmed) return null;
  const lower = trimmed.toLowerCase();
  if (STEADY_LABELS.has(lower)) return null;
  if (FAILURE_KEYWORDS.some((kw) => lower.includes(kw))) return "error";
  if (lower.startsWith(`configuring ${hostAppName().toLowerCase()}`)) return "success";
  if (SUCCESS_ALLOWLIST.some((kw) => lower.startsWith(kw))) return "success";
  return null;
}
