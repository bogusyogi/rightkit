// Whether the app may open: reads the stored receipt and checks it against the contract. Anything that is not a current
// receipt, a failed read included, keeps the gate closed; a failed read after `accept` keeps what was accepted.
// `useLegalReceiptGate` is this controller in React state.
import { useCallback, useEffect, useRef, useState } from "react";
import { legalReceiptCurrent } from "./legal-contract.js";
import type { LegalContract } from "./legal-settings.js";
import type { LegalAcceptanceRecord, LegalReceiptPort } from "./types.js";

export type LegalReceiptGateStatus = "checking" | "required" | "accepted";

export interface LegalReceiptGateState {
  status: LegalReceiptGateStatus;
  /** When the current receipt was accepted (UTC ISO-8601); `null` unless `status` is `accepted`. */
  acceptedAt: string | null;
}

export interface LegalReceiptGate extends LegalReceiptGateState {
  /** Takes the record `port.create` returned; opens the gate only if it is current. */
  accept(record: LegalAcceptanceRecord): void;
  /** Reads the receipt again. The status stays as it is until the read answers. */
  refresh(): Promise<void>;
}

export interface UseLegalReceiptGateOptions {
  /** Read the receipt again each time this turns true, such as on opening a page that shows it. */
  recheckWhen?: boolean;
  port: Pick<LegalReceiptPort, "read">;
  contract: LegalContract;
  /** Told of a failed read; it never opens the gate. */
  onError?(error: unknown): void;
}

const CHECKING: LegalReceiptGateState = Object.freeze({ status: "checking", acceptedAt: null });
const REQUIRED: LegalReceiptGateState = Object.freeze({ status: "required", acceptedAt: null });

/** The gate without React. Only the newest `refresh` or `accept` sets the state. */
function createLegalReceiptGate(options: UseLegalReceiptGateOptions, onChange: (state: LegalReceiptGateState) => void) {
  let latest = 0;
  /** An acceptance handed over by `accept`: it was just stored, so a failed read says nothing against it. */
  let kept: LegalReceiptGateState | null = null;
  const stateOf = (receipt: unknown): LegalReceiptGateState => legalReceiptCurrent(receipt, options.contract)
    ? { status: "accepted", acceptedAt: (receipt as LegalAcceptanceRecord).acceptedAt }
    : REQUIRED;
  return {
    async refresh(): Promise<void> {
      const turn = ++latest;
      let next = REQUIRED;
      try {
        next = stateOf(await options.port.read());
      } catch (error) {
        if (turn !== latest) return;
        onChange(kept ?? next); // set the gate before reporting, so a throwing onError cannot leave it at "checking"
        try {
          options.onError?.(error);
        } catch {
          // Reporting failed; the gate is already set.
        }
        return;
      }
      if (turn !== latest) return;
      if (next === REQUIRED) kept = null; // the stored receipt says otherwise
      onChange(next);
    },
    accept(record: LegalAcceptanceRecord): void {
      latest += 1;
      const state = stateOf(record);
      kept = state === REQUIRED ? null : state;
      onChange(state);
    },
    /** Drops any read still in flight. */
    cancel(): void {
      latest += 1;
    },
  };
}

/**
 * Reads the receipt on mount and again when the contract's version or documents hash changes. `port` and `onError` may
 * be new objects on every render.
 */
export function useLegalReceiptGate(options: UseLegalReceiptGateOptions): LegalReceiptGate {
  const latestOptions = useRef(options);
  latestOptions.current = options;
  const { version, documentsHash } = options.contract;
  const key = JSON.stringify([version, documentsHash]);
  const [held, setHeld] = useState<{ key: string; state: LegalReceiptGateState }>({ key, state: CHECKING });
  const gate = useRef<ReturnType<typeof createLegalReceiptGate> | null>(null);

  useEffect(() => {
    const controller = createLegalReceiptGate(
      {
        port: { read: () => latestOptions.current.port.read() },
        contract: { version, documentsHash },
        onError: (error) => latestOptions.current.onError?.(error),
      },
      (state) => setHeld({ key, state }),
    );
    gate.current = controller;
    void controller.refresh();
    return () => {
      controller.cancel();
      gate.current = null;
    };
  }, [key, version, documentsHash]);

  const accept = useCallback((record: LegalAcceptanceRecord) => gate.current?.accept(record), []);
  const refresh = useCallback(() => gate.current?.refresh() ?? Promise.resolve(), []);
  const { recheckWhen } = options;
  useEffect(() => {
    if (recheckWhen) void refresh();
  }, [recheckWhen, refresh]);
  // A state read for another contract never counts for this one.
  const state = held.key === key ? held.state : CHECKING;
  return { status: state.status, acceptedAt: state.acceptedAt, accept, refresh };
}
