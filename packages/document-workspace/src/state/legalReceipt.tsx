import { createContext, useContext } from "react";
import type { LegalAcceptanceRecord } from "@rightkit/onboarding";

/**
 * The native legal receipt as `AppRoot` read it before mounting the app.
 * Settings → About shows its time and version. `null` outside the accepted app.
 */
const LegalReceiptContext = createContext<LegalAcceptanceRecord | null>(null);

export const LegalReceiptProvider = LegalReceiptContext.Provider;

export function useLegalReceipt(): LegalAcceptanceRecord | null {
  return useContext(LegalReceiptContext);
}
