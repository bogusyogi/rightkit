// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PdfRedactBar } from "../src/documents/pdf/redact/PdfRedactBar.js";

describe("PdfRedactBar", () => {
  afterEach(() => {
    cleanup();
  });

  it("says what stays in a blacked-out copy", () => {
    render(
      <PdfRedactBar
        areas={[]}
        busy={false}
        error={null}
        savedName={null}
        onRemove={vi.fn()}
        onConfirm={vi.fn()}
      />,
    );
    const said = screen.getByText(/What stays:/).textContent;
    expect(said).toContain("size of each gap");
    expect(said).toContain("everything outside the marks");
    expect(said).toContain("signatures");
  });
});
