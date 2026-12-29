// @vitest-environment jsdom
import { act, createRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { BlockDraftProvider } from "@rightkit/document-core/app/BlockDraftContext";
import { createBlockDraftRegistry, type BlockDraftIdentity } from "@rightkit/document-core/app/blockDrafts";
import {
  HtmlSafeBlockEditor,
  type HtmlSafeBlockEditorHandle,
} from "../src/documents/html/HtmlSafeBlockEditor.js";
import { HtmlRichEditToolbar } from "../src/documents/html/HtmlRichEditToolbar.js";

let host: HTMLDivElement | null = null;
let root: ReturnType<typeof createRoot> | null = null;

afterEach(() => {
  if (root) {
    act(() => {
      root?.unmount();
    });
    root = null;
  }
  host?.remove();
  host = null;
});

it("forwards ref via React.forwardRef so React 18 hosts attach the toolbar handle", async () => {
  // React 18 requires a forward_ref exotic component to forward refs to function components.
  expect((HtmlSafeBlockEditor as unknown as { $$typeof?: symbol }).$$typeof).toBe(
    Symbol.for("react.forward_ref"),
  );

  const identity: BlockDraftIdentity = { documentPath: "/doc.html", pagePath: "index.html" };
  let discarded = 0;
  let closed = 0;
  const registry = createBlockDraftRegistry({
    commit: () => ({ ok: true }),
    discard: () => {
      discarded += 1;
    },
  });
  const began = registry.begin({
    identity,
    blockKind: "html:p",
    originalRevision: 1,
    originalText: "<p>Hello world</p>",
    targetTag: "p",
  });
  expect(began.ok).toBe(true);
  if (!began.ok) return;

  const handleRef = createRef<HtmlSafeBlockEditorHandle | null>();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);

  await act(async () => {
    root!.render(
      <BlockDraftProvider registry={registry}>
        <HtmlRichEditToolbar handleRef={handleRef} />
        <HtmlSafeBlockEditor
          ref={handleRef}
          identity={identity}
          snapshot={began.snapshot}
          onClose={() => {
            closed += 1;
          }}
        />
      </BlockDraftProvider>,
    );
  });

  expect(handleRef.current).not.toBeNull();
  expect(typeof handleRef.current?.cancel).toBe("function");
  expect(typeof handleRef.current?.done).toBe("function");
  expect(typeof handleRef.current?.toggleMark).toBe("function");

  // Exercise a handle-driven toolbar control (Cancel) wired through handleRef.
  const cancelButton = host.querySelector<HTMLButtonElement>('button[aria-label="Cancel"]');
  expect(cancelButton).not.toBeNull();
  await act(async () => {
    cancelButton!.click();
    await Promise.resolve();
  });

  expect(discarded).toBe(1);
  expect(closed).toBe(1);
});
