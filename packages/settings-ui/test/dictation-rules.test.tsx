// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { isCustomChord } from "../src/accelerator.js";
import { useScrollToAnchor } from "../src/anchor-scroll.js";
import { micAccessRow, useKeyRows } from "../src/dictation-host.js";
import { dictationLanguagePick } from "../src/dictation-settings.js";
import { useDraftCommit } from "../src/draft-commit.js";
import { useHostRead } from "../src/host-read.js";

afterEach(cleanup);

it("says what a microphone status needs", () => {
  expect(micAccessRow("authorized", false)).toBeNull();
  expect(micAccessRow(null, false)).toEqual({ reason: "loading", action: null });
  expect(micAccessRow(null, true)).toEqual({ reason: "loading", action: "retry" });
  expect(micAccessRow("not_determined", false)).toEqual({ reason: "notAsked", action: "allow" });
  expect(micAccessRow("denied_by_system", false)).toEqual({ reason: "blocked", action: "openSettings" });
  expect(micAccessRow("device_unavailable", false)).toEqual({ reason: "noDevice", action: "retry" });
  expect(micAccessRow("odd", false)).toEqual({ reason: "other", action: "retry" });
});

it("fixes the language where the engine only detects", () => {
  expect(dictationLanguagePick({ usesWhisper: true, language: "de" })).toEqual({ value: "de", fixed: false, detect: "multi" });
  expect(dictationLanguagePick({ usesWhisper: false, language: "de" })).toEqual({ value: "auto", fixed: true, detect: "auto" });
});

it("offers a key row's actions for a typed or a saved key", () => {
  const client = { set: async () => ({}), validate: async () => ({ kind: "Valid" }) } as never;
  const { result } = renderHook(() => useKeyRows(client, () => undefined));
  expect(result.current.row("a", null)).toEqual({ isSaved: false, draft: "", canSend: false, canClear: false });
  act(() => result.current.setDraft("a", " k "));
  expect(result.current.row("a", { a_saved: true })).toEqual({ isSaved: true, draft: "k", canSend: true, canClear: true });
});

it("applies the value a control hands over at the end of an edit", () => {
  const apply = vi.fn();
  const { result } = renderHook(() => useDraftCommit(50, apply));
  act(() => result.current.setDraft(60));
  expect(result.current.value).toBe(60);
  act(() => result.current.commitValue(65));
  expect(apply).toHaveBeenCalledWith(65);
  expect(result.current.value).toBe(50);
});

it("reads on open only when asked to", async () => {
  const read = vi.fn(async () => 1);
  renderHook(() => useHostRead(read));
  expect(read).not.toHaveBeenCalled();
  await act(async () => void renderHook(() => useHostRead(read, { onOpen: true })));
  expect(read).toHaveBeenCalledTimes(1);
});

it("scrolls to the asked part once the page is ready", () => {
  const scrollIntoView = vi.fn();
  const done = vi.fn();
  const targets = { speech: { current: { scrollIntoView } as unknown as HTMLElement } };
  const { rerender } = renderHook(({ ready }) => useScrollToAnchor(ready, "speech", targets, done), { initialProps: { ready: false } });
  expect(scrollIntoView).not.toHaveBeenCalled();
  rerender({ ready: true });
  expect(scrollIntoView).toHaveBeenCalledWith({ block: "start" });
  expect(done).toHaveBeenCalledTimes(1);
});

it("knows a chord of the person's own", () => {
  expect(isCustomChord({ key: "k" }, { k: "Ctrl+A" })).toBe(true);
  expect(isCustomChord({ key: "k" }, null)).toBe(false);
  expect(isCustomChord({ key: null }, {})).toBe(false);
});
