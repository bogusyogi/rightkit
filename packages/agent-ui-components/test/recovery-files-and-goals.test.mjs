import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { RecoveryScreen } from "../dist/components/connection/recovery/RecoveryScreen.js";
import FilesPanel from "../dist/components/panels/FilesPanel.js";
import { ComposerActivityStack } from "../dist/components/app/composerIsland/ComposerActivityStack.js";

const render = (component, props) => renderToStaticMarkup(h(component, props));
const has = (html, ...texts) => texts.forEach((text) => assert.ok(html.includes(text), text));
const lacks = (html, ...texts) => texts.forEach((text) => assert.ok(!html.includes(text), text));
const noop = () => {};

test("an unreachable remote offers retry, local and remote", () => {
  const html = render(RecoveryScreen, { variant: "remote-unreachable", hostLabel: "Build host", onRetry: noop, onChooseRemote: noop });
  for (const pattern of [/retry connection/i, /use local/i, /use remote/i]) assert.match(html, pattern);
});

const files = (props) => render(FilesPanel, { onClose: noop, ...props });

test("a loading file tree says so", () => {
  has(files({ status: "loading" }), 'data-testid="files-status-loading"', 'role="status"', "Loading workspace");
});

test("an unavailable workspace offers no retry without a handler", () => {
  const html = files({ status: "unavailable" });
  has(html, 'data-testid="files-status-unavailable"', "Workspace unavailable");
  lacks(html, ">Retry<");
});

test("an empty workspace says it is empty", () => {
  has(files({ status: "ready", workspaceRoot: "/work/empty", entries: [] }), "Workspace is empty", "/work/empty");
});

const goal = {
  goalId: "goal-1", objective: "Ship the corrected composer", status: "active", startedAt: new Date(0).toISOString(),
  closedAt: null, dismissedAt: null, decompositionState: "usable", planRevision: 2, completionPercent: 50,
  now: "Implement controller", next: "Verify UI", steps: [], verificationState: "pending", budgetTokens: 1000,
  tokensUsed: 200, continuationCount: 0, noProgressCount: 0,
};
const stack = (over) => render(ComposerActivityStack, {
  agents: [], goal: { ...goal, ...over }, onPauseGoal: noop, onResumeGoal: noop, onEditGoal: noop, onClearGoal: noop,
});

test("paused, blocked and achieved goals are named and cannot be paused", () => {
  for (const [status, label] of [["paused", "Goal paused"], ["blocked", "Goal blocked"], ["achieved", "Goal achieved"]]) {
    const html = stack({ status });
    has(html, label);
    lacks(html, 'aria-label="Pause goal"');
  }
});

test("a goal with no plan yet reads as plan pending", () => {
  has(stack({ completionPercent: null }), "Goal completion: plan pending");
});
