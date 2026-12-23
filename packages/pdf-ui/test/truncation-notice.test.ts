import type { ReactElement } from "react";
import { describe, expect, it } from "vitest";
import { PdfTruncationNotice } from "../src/index.js";

// The component is called as a function and its element inspected: the package has no react-dom
// for a static-markup render, and the assertion is about what the notice shows.
function noticeElement(props: Parameters<typeof PdfTruncationNotice>[0]): ReactElement | null {
  return PdfTruncationNotice(props) as ReactElement | null;
}

describe("PdfTruncationNotice", () => {
  it("renders nothing without a notice or when no page is hidden", () => {
    expect(noticeElement({ numPages: 10, shown: 3, notice: undefined })).toBeNull();
    expect(noticeElement({ numPages: 3, shown: 3, notice: "hidden" })).toBeNull();
    expect(noticeElement({ numPages: 0, shown: 0, notice: "hidden" })).toBeNull();
  });

  it("renders a node in a status paragraph", () => {
    const element = noticeElement({ numPages: 10, shown: 3, notice: "Capped" });
    expect(element?.type).toBe("p");
    expect(element?.props).toEqual({ className: "rk-pdf-notice", role: "status", children: "Capped" });
  });

  it("renders a function of shown and total in a status paragraph", () => {
    const element = noticeElement({
      numPages: 10,
      shown: 3,
      notice: ({ shown, total }) => `Showing first ${shown} of ${total} pages`,
    });
    expect(element?.type).toBe("p");
    expect(element?.props).toMatchObject({ role: "status", children: "Showing first 3 of 10 pages" });
  });
});
