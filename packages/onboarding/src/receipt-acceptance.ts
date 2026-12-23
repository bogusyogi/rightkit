import type { LegalReceiptPort } from "./types.js";

export interface LegacyReceipt<S> {
  /** `handOverLegacyStorage` from `@rightkit/tauri`. */
  handOver: (config: {
    storage: S;
    keys: string[];
    send: (values: Readonly<Record<string, string | null>>) => Promise<void>;
  }) => Promise<void>;
  storage: S;
  /** Where an earlier version kept the accepted agreement. */
  key: string;
  invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>;
}

/**
 * True when the shell holds a receipt for the current agreement. A receipt an earlier version kept
 * in the page is handed over first; the shell takes it only before its first read.
 */
export async function legalReceiptAccepted<S>(
  receiptPort: LegalReceiptPort,
  legacy?: LegacyReceipt<S>,
): Promise<boolean> {
  if (legacy) {
    await legacy
      .handOver({
        storage: legacy.storage,
        keys: [legacy.key],
        send: async (values) => {
          await legacy.invoke("legal_receipt_hand_over", { receipt: values[legacy.key] ?? "" });
        },
      })
      .catch(() => undefined);
  }
  const receipt = await receiptPort.read();
  return receipt !== null && !("record" in receipt);
}
