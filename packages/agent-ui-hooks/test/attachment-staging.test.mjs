import { test } from "node:test";
import assert from "node:assert/strict";
import {
  buildPasteToken,
  droppedFileInlineRef,
  expandPasteTokens,
  extractDroppedFiles,
  insertAtSelection,
  parsePasteTokenSeqs,
  partitionDroppedFiles,
  singlePasteTokenRe,
  toDaemonAttachments,
} from "@rightkit/agent-ui-hooks/hooks/useAttachmentStaging";

test("a paste token is anchored at the selection and expands back by its number", () => {
  const first = buildPasteToken("Pasted #1 · 120 lines");
  const second = buildPasteToken("Pasted #2 · 4 lines");
  assert.equal(insertAtSelection("before after", 7, 7, first), `before ${first} after`);
  assert.equal(insertAtSelection("abcd", 1, 3, "XY"), "aXYd");
  assert.equal(insertAtSelection("abc", 3, 3, "Z"), "abcZ");
  assert.deepEqual(parsePasteTokenSeqs(`${first} ${second} ${first}`), [1, 2, 1]);
  assert.deepEqual(parsePasteTokenSeqs("plain text"), []);
  assert.equal(singlePasteTokenRe(1).test(first), true);
  assert.equal(singlePasteTokenRe(1).test(second), false);
  assert.equal(singlePasteTokenRe(1).test(buildPasteToken("Pasted #10 · 120 lines")), false);
  assert.deepEqual(
    expandPasteTokens(`${second} then ${first}`, [{ seq: 1, text: "FULL-A" }, { seq: 2, text: "FULL-B" }]),
    { text: "FULL-B then FULL-A", usedSeqs: new Set([1, 2]) },
  );
  assert.deepEqual(
    expandPasteTokens(`x ${buildPasteToken("Pasted #9 · missing")}`, []),
    { text: "x ", usedSeqs: new Set() },
  );
});

test("operating-system drops and in-app line references are kept apart", () => {
  const os = { file: new File(["x"], "note.txt"), path: "/drop/note.txt" };
  const inApp = { path: "src/app.ts", line: 10, lineEnd: 20 };
  assert.deepEqual(partitionDroppedFiles([os, inApp]), { osDrops: [os], inAppRefs: [inApp] });
  assert.equal(droppedFileInlineRef(inApp, "/workspace"), "@line:src/app.ts:10-20");
});

test("a file exposed through both items and files is extracted once", () => {
  const file = new File(["x"], "note.txt", { type: "text/plain" });
  const result = extractDroppedFiles({
    getData: () => "",
    items: [{ kind: "file", getAsFile: () => file }],
    files: { length: 1, item: () => file },
  });
  assert.equal(result.length, 1);
  assert.equal(result[0].file, file);
});

test("only ready image bytes become daemon attachments", () => {
  const item = {
    id: "image-1",
    name: "shot.png",
    size: 4,
    mimeType: "image/png",
    kind: "image",
    state: "ready",
    data: "AQIDBA==",
    origin: "local",
  };
  assert.deepEqual(toDaemonAttachments([item]), [
    { type: "image", data: "AQIDBA==", mimeType: "image/png", id: "image-1", filename: "shot.png", sizeBytes: 4 },
  ]);
  assert.deepEqual(toDaemonAttachments([{ ...item, state: "lost" }]), []);
  assert.deepEqual(toDaemonAttachments([{ ...item, kind: "file" }]), []);
});
