import { test } from "node:test";
import assert from "node:assert/strict";
import { isRemovableAccount } from "../dist/lib/accounts/accounts.js";
import { canCreateSession, newSessionRequest } from "../dist/hooks/useNewSessionForm.js";
import { dataUrl, formatScore, imageSource, processOutputLine } from "../dist/lib/utils.js";

test("only a folder the person added can be removed", () => {
  assert.equal(isRemovableAccount({ source: "linked" }), true);
  assert.equal(isRemovableAccount({ source: "system" }), false);
  assert.equal(isRemovableAccount({}), false);
});

test("an empty model and effort are left to the daemon and tool lists are split", () => {
  const draft = { workspaceRoot: "/w", title: "t", model: "", effort: "", allowedTools: "a, b", disallowedTools: "" };
  assert.deepEqual(newSessionRequest(draft), {
    workspaceRoot: "/w",
    title: "t",
    model: undefined,
    allowedTools: ["a", "b"],
    disallowedTools: [],
    effort: undefined,
  });
  assert.equal(newSessionRequest({ ...draft, effort: "low" }).effort, "low");
});

test("a process line is read under either name", () => {
  assert.equal(processOutputLine({ lastLine: "new", lastOutputLine: "old" }), "new");
  assert.equal(processOutputLine({ lastLine: "", lastOutputLine: "old" }), "old");
  assert.equal(processOutputLine({}), undefined);
});

test("a score is shown with two decimals unless the host asks for more", () => {
  assert.equal(formatScore(0.5), "0.50");
  assert.equal(formatScore(-0.12345, 3), "-0.123");
});

test("a session is created with a folder, one at a time", () => {
  assert.equal(canCreateSession({ workspaceRoot: "/w" }, false), true);
  assert.equal(canCreateSession({ workspaceRoot: "  " }, false), false);
  assert.equal(canCreateSession({ workspaceRoot: "/w" }, true), false);
});

test("an image attachment is drawn from its data URL, nothing else is", () => {
  assert.equal(dataUrl("text/plain", "AAAA"), "data:text/plain;base64,AAAA");
  assert.equal(imageSource({ type: "image", mimeType: "image/png", data: "AAAA" }), "data:image/png;base64,AAAA");
  assert.equal(imageSource({ type: "file", mimeType: "text/plain", data: "AAAA" }), undefined);
});
