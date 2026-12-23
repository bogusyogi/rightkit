import { useEffect, type ReactNode } from "react";
import { useLegalStore } from "@rightkit/agent-ui-core/state/legal";
import LegalAcceptance from "./LegalAcceptance.js";

/**
 * Gates every host window (the main shell and the onboarding window) behind
 * the Right Suite Desktop License v1.1 first-run acceptance screen. The receipt is the native
 * legal receipt service's (read once through `useLegalStore`); the window renders nothing until
 * that read answers, so a gated window never flashes its content.
 *
 * Legal acceptance must happen before onboarding, since onboarding itself saves provider keys and
 * activates a license — both product operations the Privacy and Assent Standard requires to sit
 * behind the first-run gate.
 */
export function LegalGate({ children }: { children: ReactNode }) {
  const status = useLegalStore((state) => state.status);
  const receipt = useLegalStore((state) => state.receipt);
  const load = useLegalStore((state) => state.load);
  useEffect(() => {
    void load();
  }, [load]);
  if (status === "loading") return null;
  if (receipt === null) return <LegalAcceptance />;
  return <>{children}</>;
}

export default LegalGate;
