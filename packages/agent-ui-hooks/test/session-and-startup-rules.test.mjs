import { test } from "node:test";
import assert from "node:assert/strict";
import { openIncomingDeeplinks } from "@rightkit/agent-ui-hooks/hooks/app/useDeeplinkQueue";
import { deleteSessionAndQueue } from "@rightkit/agent-ui-hooks/hooks/useQueuedMessages";
import { railTasks } from "@rightkit/agent-ui-hooks/hooks/useSessionRail";
import { workspaceStartupTaskPhase } from "@rightkit/agent-ui-hooks/hooks/useWorkspaceStartupProjection";

test("queued messages are forgotten only once their session is deleted", async () => {
  const forgotten = [];
  await deleteSessionAndQueue("kept", async () => false, (id) => forgotten.push(id));
  await deleteSessionAndQueue("gone", async () => true, (id) => forgotten.push(id));
  assert.deepEqual(forgotten, ["gone"]);
});

test("incoming links open the last session named and queue the recipe links", () => {
  const opened = [];
  const queue = { current: [] };
  openIncomingDeeplinks(["app://recipes/a", "app://session/s1", "app://session/s2"], {
    recipePrefix: "app://recipes/",
    sessionProtocol: "app:",
    openSession: (id) => opened.push(id),
    queue,
    setSignal: () => {},
  });
  assert.deepEqual(opened, ["s2"]);
  assert.deepEqual(queue.current, ["app://recipes/a"]);
});

test("the rail falls back to the task graph, and startup tasks report their phase", () => {
  assert.deepEqual(railTasks([], [1]), [1]);
  assert.deepEqual(railTasks([2], [1]), [2]);
  assert.equal(workspaceStartupTaskPhase({ id: "shell", state: "running", required: true }, "shell"), "checkingDevShell");
  assert.equal(workspaceStartupTaskPhase({ id: "x", state: "failed", required: false }, "shell"), "failedOptional");
});
