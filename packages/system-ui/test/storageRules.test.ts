import { expect, it, vi } from "vitest";
import { updateControl } from "../src/appsScreen.js";
import { folderNotes, listedModified, openRowMenu, rowButtonHandlers, shareText, usedFraction } from "../src/storageScreen.js";

const folder = { needs_access: false, incomplete: false, limited: false };

it("asks for access before it reports unread items, and says nothing over search results", () => {
  const closed = { needs_access: true, incomplete: true, limited: true };
  expect(folderNotes(closed, "denied", false)).toEqual({ askAccess: true, partlyUnread: false, limited: false });
  expect(folderNotes(closed, "granted", false)).toEqual({ askAccess: false, partlyUnread: true, limited: false });
  expect(folderNotes(closed, null, false)).toEqual({ askAccess: false, partlyUnread: true, limited: false });
  expect(folderNotes(closed, "denied", true)).toEqual({ askAccess: false, partlyUnread: false, limited: false });
  expect(folderNotes({ ...folder, limited: true }, "granted", false)).toEqual({ askAccess: false, partlyUnread: false, limited: true });
  expect(folderNotes(null, "denied", false)).toEqual({ askAccess: false, partlyUnread: false, limited: false });
});

it("reads a volume's use only when both sizes are known", () => {
  expect(usedFraction({ total_bytes: 100, available_bytes: 25 })).toBe(0.75);
  expect(usedFraction({ total_bytes: 0, available_bytes: 0 })).toBeNull();
  expect(usedFraction({ total_bytes: null, available_bytes: 5 })).toBeNull();
});

it("never shows a share as zero", () => {
  expect(shareText(0.2)).toBe("<1%");
  expect(shareText(41.6)).toBe("42%");
});

it("uses the row's own modified time until the item has been read", () => {
  expect(listedModified({ modified: 7, is_dir: true }, false)).toEqual({ at: 7, newestInside: true });
  expect(listedModified({ modified: 7, is_dir: false }, true)).toBeNull();
  expect(listedModified({ modified: 0, is_dir: false }, false)).toBeNull();
});

it("gives a total row no menu and keeps a row button's keys, except the arrows", () => {
  const open = vi.fn();
  const event = { preventDefault: vi.fn() };
  openRowMenu(event, { path: "a", name: "a", is_dir: false, bytes: 1, summary: true }, open);
  expect(open).not.toHaveBeenCalled();
  expect(event.preventDefault).toHaveBeenCalled();
  for (const [key, stopped] of [["Enter", 1], ["ArrowDown", 0], ["ArrowUp", 0]] as const) {
    const stopPropagation = vi.fn();
    rowButtonHandlers.onKeyDown({ key, stopPropagation });
    expect(stopPropagation).toHaveBeenCalledTimes(stopped);
  }
});

it("shows a running or finished job before what the update check found", () => {
  const update = { path: "a", state: "available" } as never;
  expect(updateControl(update, { path: "a", state: "running", message: "m" } as never)?.show).toBe("running");
  expect(updateControl(update, undefined)?.show).toBe("available");
  expect(updateControl(undefined, undefined)).toBeNull();
});
