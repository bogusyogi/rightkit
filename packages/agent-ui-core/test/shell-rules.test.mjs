import { test } from "node:test";
import assert from "node:assert/strict";
import { engineApprovalWait } from "../dist/lib/sessionGroups.js";
import { isSessionTitleAccepted } from "../dist/lib/sessionTitle.js";
import { isUntrustedContent } from "../dist/lib/trust.js";
import { openWorktree } from "../dist/lib/worktrees/worktreeSession.js";
import { environmentChipLabel } from "../dist/state/environmentsStore.js";
import { hasStreamingText } from "../dist/state/streamingStore.js";

test("only tool and remote agent content marked untrusted is untrusted", () => {
  const levels = ["system", "user", "workspaceTrusted", "toolTrusted", "toolUntrusted", "remoteAgentUntrusted"];
  assert.deepEqual(levels.filter(isUntrustedContent), ["toolUntrusted", "remoteAgentUntrusted"]);
});

test("a blank session title is refused", () => {
  assert.equal(isSessionTitleAccepted("  \t"), false);
  assert.equal(isSessionTitleAccepted(" plan "), true);
});

test("the approval wait carries the open session's waiting-since", () => {
  const sessions = [{ id: "a", chatState: { needsYou: true, pendingApprovals: 1, since: "t1" } }, { id: "b" }];
  assert.deepEqual(engineApprovalWait(sessions, "a"), { engineWaitingOnApproval: true, engineWaitingSince: "t1" });
  assert.deepEqual(engineApprovalWait(sessions, "b"), { engineWaitingOnApproval: false, engineWaitingSince: null });
  assert.deepEqual(engineApprovalWait(sessions, null), { engineWaitingOnApproval: false, engineWaitingSince: null });
});

test("a worktree opens its session, or starts one in its folder", () => {
  const calls = [];
  const host = { openSession: (id) => calls.push(["open", id]), newSessionIn: (path) => calls.push(["new", path]) };
  openWorktree({ id: "s1" }, "/w", host);
  openWorktree(undefined, "/w", host);
  assert.deepEqual(calls, [["open", "s1"], ["new", "/w"]]);
});

test("the environment chip is hidden with no selection and for the unsaid environment", () => {
  const state = (selectedId) => ({
    selectedId,
    list: { environments: [{ id: "a", label: "Here" }, { id: "b", label: "Build box" }] },
  });
  assert.equal(environmentChipLabel(state(null), "Here"), null);
  assert.equal(environmentChipLabel(state("a"), "Here"), null);
  assert.equal(environmentChipLabel(state("b"), "Here"), "Build box");
});

test("an answer is streaming once it has text", () => {
  assert.equal(hasStreamingText({ streamingText: "" }), false);
  assert.equal(hasStreamingText({ streamingText: "H" }), true);
});
