import { describe, expect, it } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { useLegalReceiptGate } from "./legal-gate.js";

const contract = { version: "v3", documentsHash: "sha256:abc" } as Parameters<typeof useLegalReceiptGate>[0]["contract"];
const record = { version: "v3", documentsHash: "sha256:abc", acceptedAt: "2026-10-20T08:30:00.000Z", eligibilityBasis: "enterprise" } as const;

describe("useLegalReceiptGate", () => {
  it("stays closed on a failed read, and open on one after an acceptance", async () => {
    const errors: unknown[] = [];
    const port = { read: async () => { throw new Error("the receipt cannot be read"); } };
    const { result } = renderHook(() => useLegalReceiptGate({ port, contract, onError: (error) => errors.push(error) }));
    await waitFor(() => expect(result.current.status).toBe("required"));
    act(() => result.current.accept(record));
    await act(() => result.current.refresh());
    expect(result.current.status).toBe("accepted");
    expect(errors).toHaveLength(2);
  });

  it("closes again when a later read finds no current receipt", async () => {
    let fail = false;
    const port = {
      read: async () => {
        if (fail) throw new Error("the receipt cannot be read");
        return null;
      },
    };
    const { result } = renderHook(() => useLegalReceiptGate({ port, contract }));
    await waitFor(() => expect(result.current.status).toBe("required"));
    act(() => result.current.accept(record));
    await act(() => result.current.refresh());
    expect(result.current.status).toBe("required");
    // That read took the acceptance back, so a failed one after it does not open the gate again.
    fail = true;
    await act(() => result.current.refresh());
    expect(result.current.status).toBe("required");
  });
});
