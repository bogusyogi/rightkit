import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { filesToAttachments, imageFilesFromClipboard, matchCommands } from "@rightkit/agent-ui-web/components/inputBarHelpers";

const realFileReader = globalThis.FileReader;
beforeEach(() => {
  globalThis.FileReader = class {
    readAsDataURL(file) {
      queueMicrotask(() => {
        if (file.unreadable) return this.onerror(new Error("unreadable"));
        this.result = `data:${file.type};base64,${file.data}`;
        this.onload();
      });
    }
  };
});
afterEach(() => {
  globalThis.FileReader = realFileReader;
});

const names = (rows) => rows.map((row) => row.name);

test("commands match the first word by prefix, whatever its case", () => {
  const commands = [{ name: "Compact" }, { name: "clear" }, { name: "conduct" }];
  assert.deepEqual(names(matchCommands("/CO", commands)), ["Compact", "conduct"]);
  assert.deepEqual(names(matchCommands("/", commands)), ["Compact", "clear", "conduct"]);
  assert.deepEqual(matchCommands("/compact now", commands), []);
  assert.deepEqual(matchCommands("compact", commands), []);
});

test("at most eight commands are offered", () => {
  const commands = Array.from({ length: 12 }, (_, index) => ({ name: `c${index}` }));
  assert.equal(matchCommands("/c", commands).length, 8);
});

test("files that are not accepted images, or cannot be read, do not cost the others", async () => {
  const files = [
    { type: "image/png", data: "AA" },
    { type: "text/plain", data: "BB" },
    { type: "image/webp", unreadable: true },
    { type: "image/gif", data: "CC" },
  ];
  assert.deepEqual(await filesToAttachments(files), [
    { type: "image", mimeType: "image/png", data: "AA" },
    { type: "image", mimeType: "image/gif", data: "CC" },
  ]);
});

test("a paste is taken over only when it holds an accepted image", () => {
  const image = { type: "image/png", data: "AA" };
  const item = (type, file) => ({ type, getAsFile: () => file });
  assert.equal(imageFilesFromClipboard([item("text/plain", null)]), null);
  assert.deepEqual(imageFilesFromClipboard([item("text/plain", null), item("image/png", image)]), [image]);
  assert.deepEqual(imageFilesFromClipboard([item("image/png", null)]), []);
});
