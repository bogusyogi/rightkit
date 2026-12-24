// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { useHistoryKey, type HistoryKeyClient, type HistoryRetentionChange } from "../src/dictation-host.js";

afterEach(cleanup);

type Period = "forever" | "year" | "quarter";
const OLDER: Record<Period, number> = { forever: 0, year: 3, quarter: 8 };

function host(over: Partial<HistoryKeyClient<Period>> = {}) {
  const state = { stored: "forever" as Period, asked: [] as Period[] };
  const client: HistoryKeyClient<Period> = {
    retention: async () => state.stored,
    setRetention: async (next, mayDelete): Promise<HistoryRetentionChange> => {
      state.asked.push(next);
      if (OLDER[next] > mayDelete) return { state: "needsConfirm", wouldDelete: OLDER[next] };
      state.stored = next;
      return { state: "saved", deleted: OLDER[next] };
    },
    rotate: async () => undefined,
    ...over,
  };
  return { state, client };
}

describe("useHistoryKey retention", () => {
  it("two quick shorter choices, then Cancel: the stored period is shown", async () => {
    const { state, client } = host();
    const { result } = renderHook(() => useHistoryKey(client));
    await waitFor(() => expect(result.current.retention).toBe("forever"));
    act(() => result.current.changeRetention("year"));
    act(() => result.current.changeRetention("quarter"));
    await waitFor(() => expect(result.current.confirmRetention).toEqual({ next: "quarter", count: 8 }));
    act(() => result.current.cancelRetention());
    expect(result.current.retention).toBe("forever");
    expect(state.stored).toBe("forever");
  });

  it("yes stores the period that was asked about", async () => {
    const { state, client } = host();
    const { result } = renderHook(() => useHistoryKey(client));
    await waitFor(() => expect(result.current.retention).toBe("forever"));
    act(() => result.current.changeRetention("year"));
    await waitFor(() => expect(result.current.confirmRetention?.count).toBe(3));
    act(() => result.current.acceptRetention());
    await waitFor(() => expect(result.current.note).toEqual({ tone: "ok", kind: "retentionRemoved", count: 3 }));
    expect(result.current.retention).toBe("year");
    expect(state.stored).toBe("year");
  });

  it("a period that was stored before the removal failed is the one shown", async () => {
    let stored: Period = "forever";
    const { client } = host({
      retention: async () => stored,
      setRetention: async (next) => { stored = next; throw new Error("disk full"); },
    });
    const { result } = renderHook(() => useHistoryKey(client));
    await waitFor(() => expect(result.current.retention).toBe("forever"));
    act(() => result.current.changeRetention("year"));
    await waitFor(() => expect(result.current.note?.kind).toBe("failed"));
    expect(result.current.retention).toBe("year");
  });
});
