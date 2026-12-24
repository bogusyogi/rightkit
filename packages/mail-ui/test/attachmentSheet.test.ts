import assert from "node:assert/strict";
import test from "node:test";
import { emptySheetFileOf, sheetCutOf } from "../src/models/useAttachmentPreview";

const sheet = (rows: string[][], totalRows: number, totalCols: number) => ({
  sheetName: "Sheet 1 (CSV)",
  rows,
  totalRows,
  totalCols,
});

test("a sheet within the limits is shown whole", () => {
  assert.equal(sheetCutOf(sheet([["a", "b"]], 1, 2)), null);
});

test("rows past the row limit are cut, and no column limit is named", () => {
  assert.deepEqual(sheetCutOf(sheet([["a"]], 200, 1)), { shownRows: 120, totalRows: 200, columnLimit: null });
});

test("columns past the column limit name that limit", () => {
  assert.deepEqual(sheetCutOf(sheet([["a"]], 3, 40)), { shownRows: 3, totalRows: 3, columnLimit: 32 });
});

test("an empty sheet draws its head icon as an OOXML .xlsx file named after the sheet", () => {
  assert.deepEqual(emptySheetFileOf(sheet([], 0, 0)), {
    filename: "Sheet 1 (CSV).xlsx",
    mimeType: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  });
});

test("a sheet with rows has no empty-sheet file, and no sheet has none either", () => {
  assert.equal(emptySheetFileOf(sheet([["a"]], 1, 1)), null);
  assert.equal(emptySheetFileOf(null), null);
});
