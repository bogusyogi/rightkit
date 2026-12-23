import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { HiddenProseMirror } from "../src/upstream/eigenpal-docx-editor-react/components/DocxEditor/HiddenProseMirror";

afterEach(cleanup);

describe("readOnly", () => {
  it("is followed by the view after it has mounted, in both directions", () => {
    const { rerender } = render(<HiddenProseMirror document={null} readOnly />);
    const editable = () => document.querySelector(".ProseMirror")?.getAttribute("contenteditable");
    expect(editable()).toBe("false");
    rerender(<HiddenProseMirror document={null} readOnly={false} />);
    expect(editable()).toBe("true");
    rerender(<HiddenProseMirror document={null} readOnly />);
    expect(editable()).toBe("false");
  });
});
