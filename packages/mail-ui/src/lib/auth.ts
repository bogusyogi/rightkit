import type { AuthStatus } from "./ipc.js";
import { mailLabels } from "./host.js";

export type AuthBadge = { label: string; level: "pass" | "fail" | "none"; title: string };

/**
 * Roll an AuthStatus up to a single sender-line badge. Only DMARC says
 * "verified": it alone ties SPF and DKIM to the From domain, so a sender's own
 * passing SPF or DKIM says nothing about the address shown.
 * Returns null when there's nothing meaningful to show (no DMARC pass and no fail), so
 * the reader doesn't clutter every message with an inconclusive badge.
 */
export function authBadge(a: AuthStatus | null): AuthBadge | null {
  if (!a) return null;
  const title = mailLabels().authTitle(a.spf, a.dkim, a.dmarc);
  const anyFail = [a.spf, a.dkim, a.dmarc].includes("fail");
  const dmarcPass = a.dmarc === "pass";
  if (anyFail && !dmarcPass) return { label: mailLabels().authFailed, level: "fail", title };
  if (dmarcPass) return { label: mailLabels().authVerified, level: "pass", title };
  return null;
}
