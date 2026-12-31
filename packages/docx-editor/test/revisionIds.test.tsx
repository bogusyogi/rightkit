// A new comment never takes the id of a tracked change the file already has, even when the file has no comments.
import { act, cleanup } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { openWord, para, run, wordFile } from "./wordFile";

afterEach(cleanup);

describe("comment ids", () => {
  it("move past the revision ids of a file that has tracked changes and no comments", async () => {
    const tracked = `<w:ins w:id="1" w:author="Ann" w:date="2026-01-01T00:00:00Z">${run("Added")}</w:ins>`;
    const word = await openWord(await wordFile({ body: para("0B000001", tracked) }));
    let id: number | null = null;
    await act(async () => {
      id = word.ref.current!.addComment({ paraId: "0B000001", text: "Note", author: "Ann" });
    });
    expect(id).not.toBeNull();
    expect(id).not.toBe(1);
  });
});
