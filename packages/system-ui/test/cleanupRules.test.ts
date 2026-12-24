import { expect, it } from "vitest";
import { interruptedItems, movedNote, restoreControl, restoredNote } from "../src/cleanupScreen.js";

const words = {
  done: (bytes: number, items: number) => `done ${bytes} ${items}`,
  partly: (bytes: number, items: number, skipped: number) => `partly ${bytes} ${items} ${skipped}`,
  warned: (bytes: number, items: number) => `warned ${bytes} ${items}`,
  freeSpaceLine: (v: { volume: string }) => v.volume,
  freeSpaceCaveat: "caveat",
};
const moved = { activity_id: "a", moved_bytes: 5, moved_items: 2, skipped: [], free_space: [{ volume: "D", before_available: 1, after_available: 2 }] };

it("reports free space after a clean move and the skipped items after a partial one", () => {
  expect(movedNote(moved as never, words)).toEqual({ tone: "ok", text: "done 5 2", detail: "D caveat" });
  expect(movedNote({ ...moved, free_space: [] } as never, words).detail).toBeUndefined();
  const partly = { ...moved, skipped: [{ path: "/Users/a/x", reason: "in use" }], warnings: ["w"] };
  expect(movedNote(partly as never, words)).toEqual({ tone: "warn", text: "partly 5 2 1", detail: "~/x: in use\nw" });
});

it("leaves skipped items out of the restore note", () => {
  const result = { restored_bytes: 3, restored_items: 1, skipped: [{ path: "/a", reason: "r" }] };
  expect(restoredNote(result as never, words)).toEqual({ tone: "warn", text: "partly 3 1 1", detail: "" });
});

it("offers a retry after a failed restore, and only while something is in the Trash", () => {
  const move = { items: [{ path: "/a", restored: false, trash_path: "/t" }] } as never;
  expect(restoreControl(move, undefined, false)).toEqual({ action: "restore", disabled: false });
  expect(restoreControl(move, "why", true)).toEqual({ action: "retry", disabled: true });
  expect(restoreControl({ items: [{ path: "/a", restored: true }] } as never, undefined, false)).toEqual({ action: "restored", disabled: true });
  expect(restoreControl({ items: [] } as never, undefined, false)).toBeNull();
  expect(interruptedItems({ items: [{ path: "/a", restored: false, interrupted: "x" }, { path: "/b", restored: true, interrupted: "x" }] } as never)).toHaveLength(1);
});
