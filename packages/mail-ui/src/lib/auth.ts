import type { AuthStatus } from "./ipc.js";
import { mailLabels } from "./host.js";

export type AuthBadge = { label: string; level: "pass" | "fail" | "none"; title: string };

/**
 * Roll an AuthStatus up to a single sender-line badge. DMARC is the decisive
 * signal (it binds SPF/DKIM to the From domain); SPF/DKIM are the fallback.
 * Returns null when there's nothing meaningful to show (all none/unknown), so
 * the reader doesn't clutter every message with an inconclusive badge.
 */
export function authBadge(a: AuthStatus | null): AuthBadge | null {
  if (!a) return null;
  const title = mailLabels().authTitle(a.spf, a.dkim, a.dmarc);
  const anyFail = [a.spf, a.dkim, a.dmarc].includes("fail");
  const dmarcPass = a.dmarc === "pass";
  const anyPass = [a.spf, a.dkim].includes("pass");
  if (anyFail && !dmarcPass) return { label: mailLabels().authFailed, level: "fail", title };
  if (dmarcPass || anyPass) return { label: mailLabels().authVerified, level: "pass", title };
  return null;
}
