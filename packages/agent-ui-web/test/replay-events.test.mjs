import assert from "node:assert/strict";
import { test } from "node:test";
import { messageFromProtocolEvent, protocolEventKinds } from "../src/contexts/sessionEventFormat.ts";

test("a stored replay step is recognized without displaying the reply twice", () => {
  const message = { $kind: "assistant", content: "Saved" };
  const replay = { $kind: "assistantStepRecorded", sessionId: "a", seq: 1, message };
  const completed = { ...replay, $kind: "assistantMessageCompleted", seq: 2, phase: "final" };
  assert.ok(protocolEventKinds().includes(replay.$kind));
  assert.equal(messageFromProtocolEvent(replay), null);
  assert.deepEqual(messageFromProtocolEvent(completed), { role: "assistant", text: "Saved" });
});
