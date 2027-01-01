// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import type { BlockDraftSnapshot } from "@rightkit/document-core/app/blockDrafts";
import type { HtmlSafeBlockTarget } from "../src/documents/html/sourceMap.js";
import { useHtmlInframeTarget } from "../src/documents/html/useHtmlInframeTarget.js";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("waits for a frame whose document has no body yet, then finds the text", async () => {
  const empty = document.implementation.createHTMLDocument();
  empty.documentElement.remove();
  const ready = document.implementation.createHTMLDocument();
  ready.body.innerHTML = '<p data-vr-edit-path="0">Text</p>';
  const frame = Object.assign(new EventTarget(), { contentDocument: empty as Document });
  const deps = {
    safeIframeRef: { current: frame as unknown as HTMLIFrameElement },
    safeTarget: { childPath: [0], tagName: "P" } as unknown as HtmlSafeBlockTarget,
    mode: "preview" as const,
    blockSnapshot: {} as BlockDraftSnapshot,
    activePath: "/page.html",
    applied: "<p>Text</p>",
  };
  let found: HTMLElement | null = null;
  const Probe = () => {
    found = useHtmlInframeTarget(deps).inframeTarget;
    return null;
  };
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  expect(found).toBeNull();
  await act(async () => {
    frame.contentDocument = ready;
    await new Promise((done) => setTimeout(done, 100));
  });
  expect(found).toBe(ready.querySelector("p"));
  await act(async () => root.unmount());
});
