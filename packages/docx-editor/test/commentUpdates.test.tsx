// Comment updates made in one tick build on each other, and a reply can follow the comment it answers in the same tick.
import { act, cleanup } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { openWord, para, run, wordFile } from "./wordFile";

afterEach(cleanup);

describe("comments in a controlled list", () => {
  it("keep both comments when two are added before the next render", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("First")) + para("0B000002", run("Second")) }));
    const ref = word.ref.current!;
    await act(async () => {
      ref.addComment({ paraId: "0B000001", text: "one", author: "Ann" });
      ref.addComment({ paraId: "0B000002", text: "two", author: "Ann" });
    });
    expect(word.comments.current).toHaveLength(2);
  });

  it("accept a reply to a comment added in the same tick", async () => {
    const word = await openWord(await wordFile({ body: para("0B000001", run("First")) }));
    const ref = word.ref.current!;
    let reply: number | null = null;
    await act(async () => {
      const id = ref.addComment({ paraId: "0B000001", text: "one", author: "Ann" });
      reply = ref.replyToComment(id!, "two", "Ann");
    });
    expect(reply).not.toBeNull();
  });
});
