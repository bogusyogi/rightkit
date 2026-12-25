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
  return { hook, type, echo };
}

describe("useLauncherDraft", () => {
  it("keeps text typed after Save when the saved copy arrives late", () => {
    const { hook, type, echo } = mount();
    type("first");
    act(() => hook.result.current.save());
    type("second");
    echo();
    expect(hook.result.current.draft.fileFolders).toEqual(["second"]);
    expect(hook.result.current.dirty).toBe(true);
  });

  it("takes the saved copy when nothing was typed since Save", () => {
    const { hook, type, echo } = mount();
    type("first");
    act(() => hook.result.current.save());
    echo();
    expect(hook.result.current.draft.fileFolders).toEqual(["first"]);
    expect(hook.result.current.dirty).toBe(false);
  });
});
