import { describe, expect, it } from "vitest";
import { effectiveReadEdit } from "../src/app/shell/readEdit";

const file = { format: "md", path: "C:/notes/a.md" } as const;

describe("how a document opens", () => {
  it("opens an editable file ready to edit", () => {
    expect(effectiveReadEdit(file, {})).toBe("edit");
  });
  it("keeps the user's switch to reading", () => {
    expect(effectiveReadEdit(file, { [file.path]: false })).toBe("read");
  });
});
