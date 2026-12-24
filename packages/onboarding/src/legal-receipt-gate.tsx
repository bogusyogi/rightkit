// The first-run legal gate as a component: nothing while the stored receipt is read, `required` while it is not current,
// the children once it is. `useLegalReceiptGate` (legal-gate.ts) holds the state; this only chooses what to render.
import type { ReactNode } from "react";
import { useLegalReceiptGate, type UseLegalReceiptGateOptions } from "./legal-gate.js";

export interface LegalReceiptBoundaryProps extends UseLegalReceiptGateOptions {
  /** Rendered while the receipt is not current. Gets the gate's `accept` (hand it the record `port.create` returned) and `refresh`. */
  required(gate: Pick<ReturnType<typeof useLegalReceiptGate>, "accept" | "refresh">): ReactNode;
  children?: ReactNode;
}

export function LegalReceiptBoundary({ port, contract, onError, required, children }: LegalReceiptBoundaryProps) {
  const gate = useLegalReceiptGate({ port, contract, onError });
  if (gate.status === "checking") return null;
  if (gate.status === "required") return <>{required(gate)}</>;
  return <>{children}</>;
}
