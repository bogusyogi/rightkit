// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useFactProfile } from "../src/fact-profile.js";
import { useHostLogView } from "../src/host-read.js";
import { correctionStart } from "../src/review-queue.js";

afterEach(cleanup);

it("asks before clearing a log, then drops the shown text and says so", async () => {
  const clear = vi.fn(async () => undefined);
  const { result } = renderHook(() => useHostLogView());
  act(() => result.current.setLog("lines"));
  act(() => result.current.askClear());
  expect(result.current.confirming).toBe(true);
  act(() => result.current.cancelClear());
  expect(result.current.confirming).toBe(false);
  act(() => result.current.askClear());
  await act(async () => result.current.clear(clear, "cleared"));
  expect(clear).toHaveBeenCalledTimes(1);
  expect(result.current.confirming).toBe(false);
  expect(result.current.log).toBeNull();
  expect(result.current.status).toBe("cleared");
});

it("starts a correction from the saved one, else the item's text", () => {
  expect(correctionStart({ content: "a", decision: null })).toBe("a");
  expect(correctionStart({ content: "a", decision: { correctedContent: null } })).toBe("a");
  expect(correctionStart({ content: "a", decision: { correctedContent: "b" } })).toBe("b");
});

it("saves an answer only once something is typed", async () => {
  const question = { area: "a", key: "k" };
  const client = { status: async () => ({ enabled: false }), every: () => () => undefined } as never;
  const { result } = renderHook(() => useFactProfile(client, {} as never));
  await act(async () => undefined);
  expect(result.current.canAnswer(question as never)).toBe(false);
  act(() => result.current.setDrafts({ "a/k": " " }));
  expect(result.current.canAnswer(question as never)).toBe(false);
  act(() => result.current.setDrafts({ "a/k": "yes" }));
  expect(result.current.canAnswer(question as never)).toBe(true);
});
