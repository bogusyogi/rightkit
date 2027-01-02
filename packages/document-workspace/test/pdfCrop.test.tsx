// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { PDFDocumentProxy } from "pdfjs-dist";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PdfCropOverlay } from "../src/documents/pdf/crop/PdfCropOverlay.js";
import { PdfCropPanel } from "../src/documents/pdf/crop/PdfCropPanel.js";
import {
  areaFromCorners,
  clickPage,
  type CropInsets,
  cropLayout,
  dragArea,
  formatPageList,
  toPageSides,
} from "../src/documents/pdf/crop/pdfCropModel.js";

afterEach(cleanup);

const AREA: CropInsets = { left: 0.21, top: 0.145, right: 0.28, bottom: 0.343 };

describe("crop panel", () => {
  const panel = (area: CropInsets | null, onCrop = vi.fn(), onRemoveCrop = vi.fn()) => {
    render(
      <PdfCropPanel
        pdf={{} as PDFDocumentProxy}
        pageCount={1}
        page={1}
        rotation={0}
        pageSize={{ width: 612, height: 792 }}
        area={area}
        onArea={vi.fn()}
        selected={[1]}
        onSelect={vi.fn()}
        busy={false}
        error={null}
        status={null}
        onCrop={onCrop}
        onRemoveCrop={onRemoveCrop}
      />,
    );
    return { onCrop, onRemoveCrop };
  };

  it("crops when the dragged margins are not whole millimetres", () => {
    const { onCrop } = panel(AREA);
    fireEvent.click(screen.getByRole("button", { name: "Crop 1 page" }));
    expect(onCrop).toHaveBeenCalledOnce();
  });

  it("needs an area to crop, and none to remove a crop", () => {
    const { onRemoveCrop } = panel(null);
    expect(screen.getByRole("button", { name: "Crop 1 page" }).hasAttribute("disabled")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Remove crop" }));
    expect(onRemoveCrop).toHaveBeenCalledOnce();
  });
});

describe("crop overlay", () => {
  it("crops on a double-click inside the area only", () => {
    const onCrop = vi.fn();
    render(<PdfCropOverlay pageNumber={1} area={AREA} onChange={vi.fn()} onCrop={onCrop} />);
    const page = screen.getByRole("region", { name: "Crop page 1" });
    page.getBoundingClientRect = () => new DOMRect(0, 0, 100, 100);
    fireEvent.doubleClick(page, { clientX: 5, clientY: 5 });
    expect(onCrop).not.toHaveBeenCalled();
    fireEvent.doubleClick(page, { clientX: 50, clientY: 40 });
    expect(onCrop).toHaveBeenCalledOnce();
  });
});

describe("crop model", () => {
  it("keeps a dragged area on the page", () => {
    expect(areaFromCorners(0.5, 0.5, 0.505, 0.9)).toBeNull();
    const moved = dragArea(AREA, "move", 1, -1);
    expect(moved.right).toBeCloseTo(0);
    expect(moved.top).toBeCloseTo(0);
    expect(moved.left).toBeCloseTo(AREA.left + AREA.right);
  });

  it("turns the sides back to those of a page that is shown turned", () => {
    const seen: CropInsets = { left: 1, top: 2, right: 3, bottom: 4 };
    expect(toPageSides(seen, 0)).toEqual(seen);
    // Turned clockwise, the page's own left side is shown at the top.
    expect(toPageSides(seen, 90)).toEqual({ left: 2, top: 3, right: 4, bottom: 1 });
    expect(toPageSides(seen, 180)).toEqual({ left: 3, top: 4, right: 1, bottom: 2 });
    expect(toPageSides(seen, -90)).toEqual({ left: 4, top: 1, right: 2, bottom: 3 });
  });

  it("selects pages by click and Shift-click, and writes them as a list", () => {
    const some = clickPage(clickPage([], 2, null, false), 5, 2, true);
    expect(some).toEqual([2, 3, 4, 5]);
    expect(formatPageList([...clickPage(some, 3, 5, false), 9])).toBe("2, 4-5, 9");
  });

  it("changes the chosen pages and keeps every page in place", () => {
    expect(cropLayout(3, [2], AREA, () => 0).slots).toEqual([
      { page: 1, degrees: 0 },
      { page: 2, degrees: 0, crop: AREA },
      { page: 3, degrees: 0 },
    ]);
    expect(cropLayout(2, [1], null, () => 0).slots).toEqual([
      { page: 1, degrees: 0, uncrop: true },
      { page: 2, degrees: 0 },
    ]);
  });
});
