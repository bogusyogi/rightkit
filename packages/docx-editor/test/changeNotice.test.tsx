import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createBlankDocxBuffer } from "../src/documents/docx/blankDocx";
import type { DocxEditorDialogs } from "../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/DocxEditorDialogs";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";

// The dialogs are replaced by one button that applies footnote properties, an edit with no body
// transaction. The editor's own handling of that edit is what is tested.
vi.mock("../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/DocxEditorDialogs", () => ({
  DocxEditorDialogs: (props: Parameters<typeof DocxEditorDialogs>[0]) => (
    <button type="button" onClick={() => props.onApplyFootnoteProperties({ numFmt: "lowerRoman" }, {})}>
      apply footnotes
    </button>
  ),
}));

afterEach(cleanup);

describe("change notice", () => {
  it("is raised for an edit that does not go through the body", async () => {
    const onChange = vi.fn();
    const buffer = createBlankDocxBuffer();
    render(<DocxEditor documentBuffer={buffer} onChange={onChange} />);
    const apply = await screen.findByText("apply footnotes", {}, { timeout: 10_000 });
    onChange.mockClear();
    fireEvent.click(apply);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange.mock.calls[0]?.[0].package.document.finalSectionProperties.footnotePr).toEqual({
      numFmt: "lowerRoman",
    });
  });
});
