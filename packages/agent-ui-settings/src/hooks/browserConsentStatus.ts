import type { BrowserConsentReceipt } from "./useBrowserConsent.js";

export type BrowserConsentStatus = "revoked" | "active" | "expired";

/** A revoked receipt stays revoked even if its active flag is still set. */
export function browserConsentStatus(
  receipt: Pick<BrowserConsentReceipt, "revokedAtMs" | "active">,
): BrowserConsentStatus {
  if (receipt.revokedAtMs !== null) return "revoked";
  return receipt.active ? "active" : "expired";
}

/** A receipt that names no domains covers them all. */
export function consentDomains(receipt: Pick<BrowserConsentReceipt, "domains">, allDomains: string): string {
  return receipt.domains ? receipt.domains.join(", ") : allDomains;
}
