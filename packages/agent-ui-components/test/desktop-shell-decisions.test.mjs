import { test } from "node:test";
import assert from "node:assert/strict";
import { reportUndoRunFiles } from "../dist/components/review/undoRunFiles.js";
import { resetStore } from "../dist/components/review/useRunChangesState.js";
import { runSessionConfirm, submitSessionRename } from "../dist/hooks/app/useSessionDialogs.js";
import { connectionRecovery } from "../dist/hooks/useRecoveryScreen.js";
import { startSessionInWorkspace } from "../dist/lib/shellLayout.js";

const wording = {
  unavailable: "none yet",
  nothing: "nothing",
  reverted: (n) => `${n} back`,
  partly: (n, failed) => `${n} back, ${failed} not`,
};

test("an undo tells the user once what happened", async () => {
  const told = [];
  const notify = (message, tone) => told.push([message, tone]);
  await reportUndoRunFiles(null, "/w", [{ filePath: "a" }], wording, notify);
  resetStore({ summary: { runId: "run-1" }, inventory: { entries: [] }, stages: new Map() });
  await reportUndoRunFiles({ url: "http://127.0.0.1:1", token: "" }, "/w", [{ filePath: "a" }], wording, notify);
  resetStore();
  assert.deepEqual(told, [["none yet", "error"], ["nothing", "info"]]);
});

test("a rename is sent before its prompt closes, and no target only closes", () => {
  const log = [];
  const actions = { renameSession: (id, title) => log.push(`rename:${id}:${title}`) };
  const close = () => log.push("close");
  submitSessionRename({ id: "s1" }, "New", actions, close);
  submitSessionRename(null, "New", actions, close);
  assert.deepEqual(log, ["rename:s1:New", "close", "close"]);
});

test("a confirmation acts on the session it asked about, then closes", () => {
  const log = [];
  const actions = {
    archiveSession: (id, title) => log.push(`archive:${id}:${title}`),
    deleteSelectedSession: (id) => log.push(`delete:${id}`),
  };
  const close = () => log.push("close");
  runSessionConfirm({ action: "delete", id: "s1", title: "One" }, actions, close);
  runSessionConfirm({ action: "archive", id: "s2", title: "Two" }, actions, close);
  runSessionConfirm(null, actions, close);
  assert.deepEqual(log, ["delete:s1", "close", "archive:s2:Two", "close", "close"]);
});

function recovery(overrides = {}) {
  const log = [];
  const view = connectionRecovery({
    config: { url: "http://host" },
    health: null,
    projection: { detail: "refused" },
    retryConnection: () => log.push("retry"),
    connectToLaunched: () => log.push("launched"),
    launchDaemon: () => log.push("launch"),
    connectTo: (next) => log.push(`connect:${next.url}:${next.token}`),
    showRemoteForm: true,
    setShowRemoteForm: (open) => log.push(`form:${open}`),
    ...overrides,
  });
  return { ...view, log };
}

test("a recovery screen shows only while a failed connection has nothing healthy to show", () => {
  assert.equal(recovery({ health: { ok: true } }).recovery, null);
  assert.equal(recovery({ health: { ok: true } }).engineReady, true);
  assert.equal(recovery({ projection: null }).recovery, null);
  const failed = recovery();
  assert.equal(failed.engineReady, false);
  assert.equal(failed.recovery.variant, "local-unavailable");
  assert.equal(failed.recovery.detail, "refused");
});

test("the remote form closes before what it was used for runs", () => {
  const submitted = recovery();
  submitted.recovery.onSubmitRemote("http://remote");
  assert.deepEqual(submitted.log, ["form:false", "connect:http://remote:"]);
  const local = recovery();
  local.recovery.onSwitchToLocalFromRemote();
  assert.deepEqual(local.log, ["form:false", "launch"]);
});

test("a session starts only after the workspace is set", () => {
  const log = [];
  startSessionInWorkspace("/w", {
    setWorkspace: (path) => log.push(`workspace:${path}`),
    newSession: (driver) => log.push(`new:${driver}`),
    driverKind: "native",
  });
  assert.deepEqual(log, ["workspace:/w", "new:native"]);
});
