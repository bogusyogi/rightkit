import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { awaySummaryState, driverSurfaces, sessionBadgeValue } from "../dist/components/workbench/sessionRules.js";
import { extractCommandExit } from "../dist/components/workbench/transcriptParsing.js";
import { sessionToolApproval } from "../dist/components/workbench/useToolApproval.js";
import { findKeyAction } from "../dist/components/workbench/useConversationFind.js";

test("only an external conductor has a strip, and only claude a sign-in line and harness", () => {
  assert.deepEqual(driverSurfaces(undefined), { external: null, authMethod: false, harnessStatus: false, claudeUsage: false });
  assert.deepEqual(driverSurfaces("native"), { external: null, authMethod: false, harnessStatus: false, claudeUsage: false });
  assert.deepEqual(driverSurfaces("codex"), { external: "codex", authMethod: false, harnessStatus: false, claudeUsage: false });
  assert.deepEqual(driverSurfaces("claude"), { external: "claude", authMethod: true, harnessStatus: true, claudeUsage: true });
});

test("a session badge shows a trimmed value or nothing", () => {
  assert.equal(sessionBadgeValue("  dev "), "dev");
  assert.equal(sessionBadgeValue("   "), null);
  assert.equal(sessionBadgeValue(null), null);
});

test("a return digest is hidden only with no summary and none to ask for", () => {
  assert.equal(awaySummaryState(null, false), null);
  assert.equal(awaySummaryState(null, true), "ready");
  assert.equal(awaySummaryState({ hasActivity: false }, false), "quiet");
  assert.equal(awaySummaryState({ hasActivity: false }, true), "ready");
  assert.equal(awaySummaryState({ hasActivity: true }, false), "updates");
});

test("a command passed only when it exited 0", () => {
  assert.deepEqual(extractCommandExit("exit code: 0"), { code: 0, passed: true });
  assert.deepEqual(extractCommandExit("Exit: 2"), { code: 2, passed: false });
  assert.equal(extractCommandExit("no code here"), null);
});

const words = { approvedNote: "yes please", deniedNote: "no thanks", approved: "Yes", denied: "No", failed: (m) => `Failed: ${m}` };

test("a decision is sent to the session with its note and its outcome reported", async () => {
  const bodies = [];
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      bodies.push({ path: request.url, body: JSON.parse(body) });
      response.setHeader("content-type", "application/json");
      response.end("{}");
    });
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const config = { url: `http://127.0.0.1:${server.address().port}/`, token: "test" };
  const seen = [];
  const host = sessionToolApproval({
    config,
    sessionId: "s1",
    toolCallId: "t1",
    words,
    onApprove: () => seen.push("approve"),
    onDeny: () => seen.push("deny"),
    onStatus: (status) => seen.push(status),
  });
  try {
    await host.resolve(true);
    await host.resolve(false);
  } finally {
    server.close();
    server.closeAllConnections();
  }
  assert.deepEqual(bodies, [
    { path: "/sessions/s1/tool-approval", body: { toolCallId: "t1", approved: true, reason: "yes please" } },
    { path: "/sessions/s1/tool-approval", body: { toolCallId: "t1", approved: false, reason: "no thanks" } },
  ]);
  host.onResolved(true);
  host.onResolved(false);
  host.onFailed("boom");
  assert.deepEqual(seen, ["Yes", "approve", "No", "deny", "Failed: boom"]);
});

test("nothing can be sent without a session", () => {
  assert.equal(sessionToolApproval({ config: null, sessionId: null, toolCallId: "t1" }).resolve, null);
});

test("the find box steps with Enter and Shift+Enter, closes with Escape and leaves other keys", () => {
  assert.equal(findKeyAction({ key: "Enter", shiftKey: false }), "next");
  assert.equal(findKeyAction({ key: "Enter", shiftKey: true }), "previous");
  assert.equal(findKeyAction({ key: "Escape", shiftKey: false }), "close");
  assert.equal(findKeyAction({ key: "a", shiftKey: false }), null);
});
