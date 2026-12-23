import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { createBlankDocxBuffer } from "../src/documents/docx/blankDocx";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";

afterEach(cleanup);

describe("host-owned toolbar", () => {
  it("renders the host's toolbar with the editor's commands", async () => {
    const buffer = createBlankDocxBuffer();
    render(
      <DocxEditor
        documentBuffer={buffer}
        renderToolbar={(context) => (
          <div>{`host toolbar ${typeof context.format} ${typeof context.save}`}</div>
        )}
      />,
    );
    expect(await screen.findByText("host toolbar function function", {}, { timeout: 10_000 })).toBeTruthy();
  });

  it("does not render it for a read-only document", async () => {
    const buffer = createBlankDocxBuffer();
    render(
      <DocxEditor documentBuffer={buffer} readOnly renderToolbar={() => <div>host toolbar</div>} />,
    );
    await expect.poll(() => document.querySelector(".ProseMirror"), { timeout: 10_000 }).toBeTruthy();
    expect(screen.queryByText("host toolbar")).toBeNull();
  });
});
