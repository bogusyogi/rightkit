// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { useLauncherDraft, type LauncherConfig } from "../src/launcher-lists-logic.js";

afterEach(() => cleanup());

const labels = { aliasNeedsNameAndAlias: "", aliasFormat: "", aliasTaken: "" };

function mount() {
  const sent: LauncherConfig[] = [];
  const hook = renderHook(({ raw }) => useLauncherDraft(raw, (next) => sent.push(next), labels), {
    initialProps: { raw: "" },
  });
  const type = (folder: string) =>
    act(() => hook.result.current.edit({ ...hook.result.current.draft, fileFolders: [folder] }));
  const echo = () => hook.rerender({ raw: JSON.stringify(sent.at(-1)) });
  const outside = (folder: string) =>
    hook.rerender({ raw: JSON.stringify({ ...hook.result.current.draft, fileFolders: [folder] }) });
  return { hook, type, echo, outside, sent };
}

describe("useLauncherDraft", () => {
  it("keeps text typed after Save when the saved copy arrives late", () => {
    const { hook, type, echo } = mount();
    type("first");
    act(() => void hook.result.current.save());
    type("second");
    echo();
    expect(hook.result.current.draft.fileFolders).toEqual(["second"]);
    expect(hook.result.current.dirty).toBe(true);
  });

  it("keeps the edit when a Save failed and something changed outside, and says so before overwriting", () => {
    const { hook, type, outside, sent } = mount();
    type("mine");
    act(() => void hook.result.current.save());
    outside("theirs");
    expect(hook.result.current.draft.fileFolders).toEqual(["mine"]);
    expect(hook.result.current.outsideChanged).toBe(true);
    let wrote = true;
    act(() => void (wrote = hook.result.current.save()));
    expect([wrote, sent.length]).toEqual([false, 1]);
    act(() => void (wrote = hook.result.current.save()));
    expect([wrote, sent.length]).toEqual([true, 2]);
    expect(hook.result.current.outsideChanged).toBe(false);
  });

  it("reload takes the copy saved outside", () => {
    const { hook, type, outside } = mount();
    type("mine");
    outside("theirs");
    act(() => hook.result.current.reload());
    expect(hook.result.current.draft.fileFolders).toEqual(["theirs"]);
    expect(hook.result.current.dirty).toBe(false);
  });

  it("takes the saved copy when nothing was typed since Save", () => {
    const { hook, type, echo } = mount();
    type("first");
    act(() => void hook.result.current.save());
    echo();
    expect(hook.result.current.draft.fileFolders).toEqual(["first"]);
    expect(hook.result.current.dirty).toBe(false);
  });
});
