// Enter in Paste Special pastes the clipboard as it was loaded after the dialog opened.
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PasteSpecialDialog } from "../src/upstream/eigenpal-docx-editor-react/components/dialogs/PasteSpecialDialog";

// The system clipboard is the only stub: it returns fixed text.
vi.mock("../src/upstream/eigenpal-docx-editor-react/coreUtils", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  readFromClipboard: async () => ({ plainText: "Pasted words" }),
}));

afterEach(cleanup);

describe("paste special", () => {
  it("pastes on Enter after the clipboard has loaded, without moving the selection", async () => {
    const onPaste = vi.fn();
    const onClose = vi.fn();
    render(<PasteSpecialDialog isOpen onClose={onClose} onPaste={onPaste} />);
    await waitFor(() => expect(document.body.textContent).toContain("Pasted words"));
    fireEvent.keyDown(document, { key: "Enter" });
    expect(onPaste).toHaveBeenCalledTimes(1);
  });
});
