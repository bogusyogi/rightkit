import { test } from "node:test";
import assert from "node:assert/strict";
import { formatBytes, parseBracketedNotice, parseExternalizedOutput, stripAgentBookkeeping } from "../dist/lib/messageNotices.js";
import {
  insertOrchestrationNotice,
  insertOrchestrationNoticeFromRoster,
  mergeOrchestrationNotices,
  orchestrationNoticeForSpawn,
} from "../dist/lib/orchestrationNotices.js";
import { classifyStatusForToast } from "../dist/lib/statusToast.js";

test("externalized output keeps what a person needs and drops the model-facing header", () => {
  const parsed = parseExternalizedOutput(
    [
      "[Large tool output externalized]",
      "Full output: .results/8d4da951.txt",
      "Reference: ref:8d4da951691394423d7e3b1a02314744",
      "Bytes: 12667",
      "",
      "--- head ---",
      "    1:204: # HEADING",
    ].join("\n"),
  );
  assert.equal(parsed.bytes, 12667);
  assert.ok(parsed.preview.startsWith("--- head ---"));
  assert.equal(parsed.preview.includes("8d4da951691394423d7e3b1a02314744"), false);
  assert.equal(parseExternalizedOutput("total 24\ndrwxr-xr-x  5 user"), null);
});

test("byte counts read as sizes", () => {
  assert.equal(formatBytes(512), "512 B");
  assert.equal(formatBytes(4096), "4.0 KB");
  assert.equal(formatBytes(12667), "12 KB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MB");
});

test("only a whole-body bracketed notice is treated as status", () => {
  const notice = parseBracketedNotice("[Loop-safety gate: diagnostics could not verify 1 edited file(s); failing closed.]");
  assert.ok(notice.includes("Loop-safety gate"));
  assert.equal(notice.startsWith("["), false);
  assert.equal(parseBracketedNotice("I edited [the gate] and it now fails closed."), null);
  assert.equal(parseBracketedNotice("[TODO]"), null);
});

test("agent bookkeeping lines are removed without editing inside a line", () => {
  assert.equal(
    stripAgentBookkeeping(["Todos (0/2 done):", "[~] Verifying bridge", "[ ] Wave 1", "real output line"].join("\n")),
    "real output line",
  );
  const failure = "ssh: connect to host 192.0.2.3 port 22: Operation not permitted";
  assert.equal(stripAgentBookkeeping(`${failure}\n---EXIT 0---`), failure);
  const line = "echo '---EXIT 0---' is how the harness marks the end";
  assert.equal(stripAgentBookkeeping(line), line);
});

const spawn = {
  $kind: "subAgentSpawned",
  sessionId: "parent",
  seq: 2,
  createdAt: "2026-07-15T10:00:01Z",
  subSessionId: "child-1",
  role: "researcher",
  taskTitle: "verify the repository map",
};
const user = { $kind: "user", id: "user-1", createdAt: "2026-07-15T10:00:00Z", content: "Review.", pinned: false };

test("a spawned agent gets one visible handoff after the user turn", () => {
  const notice = orchestrationNoticeForSpawn(spawn);
  assert.equal(notice.$kind, "assistant");
  for (const part of ["Started the researcher", "verify the repository map"]) assert.ok(notice.content.includes(part));
  const twice = insertOrchestrationNotice(insertOrchestrationNotice([user], spawn), spawn);
  assert.deepEqual(twice.map((m) => m.id), ["user-1", "orchestrator-subagent-child-1"]);
});

test("a handoff survives a later transcript load and is recovered from the roster", () => {
  const merged = mergeOrchestrationNotices([user], insertOrchestrationNotice([], spawn));
  assert.deepEqual(merged.map((m) => m.id), ["user-1", "orchestrator-subagent-child-1"]);
  const recovered = insertOrchestrationNoticeFromRoster([user], { subSessionId: "child-1", role: "researcher" }, spawn.createdAt);
  assert.deepEqual(recovered.map((m) => m.id), ["user-1", "orchestrator-subagent-child-1"]);
  const deduplicated = insertOrchestrationNotice(recovered, spawn);
  assert.equal(deduplicated.length, 2);
  assert.ok(deduplicated[1].content.includes("Started the researcher"));
});

test("status toasts: failures, listed successes, nothing for routine labels", () => {
  for (const message of ["Delete failed", "Local engine unavailable", "Could not save provider key", "Settings save failed: 500"]) {
    assert.equal(classifyStatusForToast(message), "error", message);
  }
  for (const message of ["Session deleted", "Settings saved.", "Settings saved. Restart the daemon to apply changes."]) {
    assert.equal(classifyStatusForToast(message), "success", message);
  }
  for (const message of ["Ready", "Preview mode", "  ready  ", "Model set to Medium", "Resuming...", "", "   "]) {
    assert.equal(classifyStatusForToast(message), null, message);
  }
});
