import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { createBlankDocxBuffer } from "../src/documents/docx/blankDocx";
import { DocxEditor } from "../src/upstream/eigenpal-docx-editor-react/hostToolbar";

afterEach(cleanup);

const frames = async (count: number) => {
  for (let i = 0; i < count; i++) await act(() => new Promise((done) => requestAnimationFrame(() => done(undefined))));
};

const open = async () => {
  const buffer = createBlankDocxBuffer();
  render(
    <>
      <input aria-label="search open tabs" />
      <button type="button">a tab</button>
      <DocxEditor documentBuffer={buffer} renderToolbar={() => <div>ready</div>} />
    </>,
  );
};

describe("a document that finishes loading", () => {
  it("leaves the caret in the field the user is typing in", async () => {
    await open();
    const search = screen.getByLabelText("search open tabs");
    search.focus();
    await screen.findByText("ready", {}, { timeout: 10_000 });
    await waitFor(() => expect(document.querySelector(".ProseMirror")).toBeTruthy(), { timeout: 10_000 });
    await frames(6);
    expect(document.activeElement).toBe(search);
  });

  it("takes the focus from the tab that opened it", async () => {
    await open();
    screen.getByText("a tab").focus();
    await waitFor(() => expect(document.activeElement?.classList.contains("ProseMirror")).toBe(true), { timeout: 10_000 });
  });
});
