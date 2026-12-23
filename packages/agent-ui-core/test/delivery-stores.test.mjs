import { test, beforeEach, afterEach } from "node:test";
import assert from "node:assert/strict";
import { useAttentionStore } from "@rightkit/agent-ui-core/state/attentionStore";
import { useDeliveryStore } from "@rightkit/agent-ui-core/state/deliveryStore";
import { useEnvironmentsStore } from "@rightkit/agent-ui-core/state/environmentsStore";
import {
  createWorktree,
  listProjectWorktrees,
  normalizePath,
  parseWorktreeList,
  partitionWorktreesByRegisteredProject,
  worktreeMapsEqual,
} from "@rightkit/agent-ui-core/lib/worktrees/worktreeProjectionManager";

const realFetch = globalThis.fetch;
const config = { url: "http://127.0.0.1:1", token: "x" };
const root = "/work/code";
const json = (body) => new Response(JSON.stringify(body), { status: 200 });
const answer = (...bodies) => {
  globalThis.fetch = async () => json(bodies.shift());
};
const offline = (message) => {
  globalThis.fetch = async () => {
    throw new Error(message);
  };
};

beforeEach(() => {
  useAttentionStore.getState().reset();
  useDeliveryStore.getState().reset();
  useEnvironmentsStore.getState().reset();
});
afterEach(() => {
  globalThis.fetch = realFetch;
});

const attention = () => useAttentionStore.getState();
const item = (id, state) => ({ id, kind: "k", title: "", body: "", source: "s", createdAt: "u", updatedAt: "u", state, read: false });
const listing = (items, counts) => ({
  workspaceRoot: root,
  density: "normal",
  quietHoursActive: false,
  counts: { unread: 0, working: 0, needsInput: 0, failed: 0, complete: 0, snoozed: 0, ...counts },
  items,
});

test("loaded attention keeps density and counts and is urgent", async () => {
  answer(listing([item("a", "needsInput"), item("b", "unread")], { needsInput: 1, unread: 1 }));
  await attention().loadItems(config, root);
  assert.equal(attention().list.density, "normal");
  assert.equal(attention().counts().needsInput, 1);
  assert.equal(attention().urgent(), true);
});

test("changing an item's state keeps the other items", async () => {
  answer(listing([item("a", "unread"), item("b", "unread")], { unread: 2 }), { updated: true });
  await attention().loadItems(config, root);
  assert.equal(await attention().setItemState(config, root, "a", "needsInput"), true);
  assert.deepEqual(attention().list.items.map((row) => [row.id, row.state]), [["a", "needsInput"], ["b", "unread"]]);
});

test("a snoozed item is marked and counted", async () => {
  answer(listing([item("a", "unread")], { unread: 1 }), { saved: true });
  await attention().loadItems(config, root);
  assert.equal(await attention().snoozeItem(config, root, "a", "unix:999"), true);
  assert.equal(attention().list.items[0].state, "snoozed");
  assert.equal(attention().counts().snoozed, 1);
});

test("the saved notification policy is the daemon's answer", async () => {
  const policy = { workspaceRoot: root, enabled: false, quietProgressSpam: false, maxItemsPerSession: 5, persistCompleteForHours: 1 };
  answer({ ...policy, maxItemsPerSession: 4 });
  assert.equal(await attention().savePolicy(config, policy), true);
  assert.equal(attention().policy.maxItemsPerSession, 4);
});

test("a deep link resolves to the daemon's path", async () => {
  answer({ resolved: true, target: "pr", path: "/attention/pr", params: { id: "42" } });
  const result = await attention().resolveDeeplinkTarget(config, root, "pr", { id: "42" });
  assert.equal(result.path, "/attention/pr");
});

const delivery = () => useDeliveryStore.getState();
const record = (commandId, extra = {}) => ({
  commandId,
  command: "git",
  args: ["branch"],
  cwd: root,
  startedAt: "unix:1",
  finishedAt: "unix:2",
  exitCode: 0,
  status: "exited",
  stdoutTail: "* main",
  stderrTail: "",
  hostKind: "local",
  ...extra,
});

test("the delivery snapshot loads and clears its pending flag", async () => {
  answer({ gitBinary: "git", capabilities: [{ kind: "pullRequest", available: false }] });
  await delivery().loadSnapshot(config, root, "local");
  assert.equal(delivery().snapshotPending, false);
  assert.equal(delivery().snapshot.gitBinary, "git");
  assert.equal(delivery().snapshot.capabilities[0].available, false);
});

test("listing branches records the command in history", async () => {
  answer(record("delivery-cmd-1"));
  await delivery().loadBranches(config, root);
  assert.deepEqual(delivery().history.map((row) => [row.command, row.actionLabel]), [["git", "list branches"]]);
  assert.equal(delivery().error, null);
});

test("a failed commit surfaces stderr", async () => {
  answer({ command: "git commit", exitCode: 128, stdout: "", stderr: "fatal: not a git repository", status: "exited" });
  assert.equal(await delivery().commitChanges(config, { workspaceRoot: root, message: "x" }), false);
  assert.match(delivery().error, /not a git repository/);
});

test("a delivery request that throws records the error", async () => {
  offline("network down");
  assert.equal(await delivery().pullBranch(config, root), false);
  assert.equal(delivery().error, "network down");
});

test("delivery history can be cleared", async () => {
  answer(record("delivery-cmd-2"));
  await delivery().loadBranches(config, root);
  assert.equal(delivery().history.length, 1);
  delivery().clearHistory();
  assert.equal(delivery().history.length, 0);
});

const environments = () => useEnvironmentsStore.getState();
const environment = (id, label, runtimeSupported) => ({ id, label, kind: id, runtimeSupported, providers: [] });
const local = environment("local", "Local", true);
const ssh = environment("ssh", "SSH", false);
const environmentList = (selectedId, rows) => ({ selectedId, environments: rows, generatedAt: "unix:1" });

test("the selected environment comes from the list answer", async () => {
  answer(environmentList("local", [local, ssh]));
  await environments().loadList(config, root);
  assert.equal(environments().selectedId, "local");
  assert.equal(environments().listPending, false);
});

test("an unsupported saved environment offers a supported fallback", async () => {
  answer(environmentList("ssh", [ssh, local]));
  await environments().loadList(config, root);
  assert.equal(environments().selectedId, "ssh");
  assert.equal(environments().fallbackId, "local");
});

test("a saved selection becomes the selected environment", async () => {
  answer({ environmentId: "worktree", saved: true });
  assert.equal(await environments().select(config, root, "worktree"), true);
  assert.equal(environments().selectedId, "worktree");
});

test("a test result is kept under its environment", async () => {
  answer({ environmentId: "local", reachable: true, latencyMs: 42, testedAt: "unix:2" });
  await environments().test(config, root, "local");
  assert.equal(environments().testResults.local.latencyMs, 42);
});

test("a setup script run is kept under its run id", async () => {
  answer({ runId: "setup-run-1", scriptId: "local.bootstrap", state: "completed" });
  const run = await environments().runScript(config, root, "local.bootstrap");
  assert.equal(run.runId, "setup-run-1");
  assert.equal(environments().scriptRuns["setup-run-1"].state, "completed");
});

test("a failed environment listing surfaces its error", async () => {
  offline("store offline");
  await environments().loadList(config, root);
  assert.equal(environments().error, "store offline");
});

test("an environment record is found by id or is null", async () => {
  answer(environmentList(null, [ssh, local]));
  await environments().loadList(config, root);
  assert.equal(environments().getRecord("local").label, "Local");
  assert.equal(environments().getRecord("missing"), null);
});

const porcelain = (...blocks) => blocks.map((lines) => `${lines.join("\n")}\n\n`).join("");
const main = (path) => [`worktree ${path}`, "HEAD abc", "branch refs/heads/main"];
const feature = (path) => [`worktree ${path}`, "HEAD def", "branch refs/heads/feature"];
const listed = (cwd, stdoutTail) => record("cmd-1", { cwd, stdoutTail });

test("porcelain output gives branch, detached and unborn worktrees", () => {
  const entries = parseWorktreeList(porcelain(main("/repo"), ["worktree /repo-detached", "HEAD def"], ["worktree /repo-empty"]));
  assert.deepEqual(entries.map((entry) => [entry.path, entry.branch, entry.headState]), [
    ["/repo", "main", "branch"],
    ["/repo-detached", "", "detached"],
    ["/repo-empty", "", "unborn"],
  ]);
});

test("concurrent worktree listings share one request and omit the project checkout", async () => {
  let calls = 0;
  globalThis.fetch = async () => {
    calls += 1;
    return json(listed("/shared", porcelain(main("/shared"), feature("/shared-feature"))));
  };
  const project = { id: "p", path: "/shared" };
  const [first, second] = await Promise.all([listProjectWorktrees(config, project), listProjectWorktrees(config, project)]);
  assert.deepEqual(first.map((entry) => entry.path), ["/shared-feature"]);
  assert.deepEqual(second, first);
  assert.equal(calls, 1);
});

test("a listing overtaken by a new worktree is read again", async () => {
  let release;
  let reads = 0;
  globalThis.fetch = async (url, init) => {
    if (init.method !== "GET") return json({ exitCode: 0, path: "/stale-feature", branch: "feature" });
    reads += 1;
    if (reads === 1) return new Promise((resolve) => (release = () => resolve(json(listed("/stale", porcelain(main("/stale")))))));
    return json(listed("/stale", porcelain(main("/stale"), feature("/stale-feature"))));
  };
  const project = { id: "p", path: "/stale" };
  const pending = listProjectWorktrees(config, project);
  await createWorktree(config, project, { branch: "feature" });
  release();
  assert.deepEqual((await pending).map((entry) => entry.path), ["/stale-feature"]);
});

const tree = (path, branch) => ({ path, branch, label: "same", name: "same", projectDirectory: "/repo", worktreeRoot: path, headState: "branch", worktreeSource: "existing" });

test("worktree paths use forward slashes without a trailing one", () => {
  assert.equal(normalizePath("\\repo\\"), "/repo");
});

test("a changed branch makes two worktree maps differ", () => {
  const map = (branch) => new Map([["/repo", [tree("/feature", branch)]]]);
  assert.equal(worktreeMapsEqual(map("main"), map("main")), true);
  assert.equal(worktreeMapsEqual(map("main"), map("other")), false);
});

test("a worktree list shared by registered projects appears once, without the projects themselves", () => {
  const result = partitionWorktreesByRegisteredProject(
    [{ path: "/repo" }, { path: "/feature" }],
    new Map([
      ["/repo", [tree("/feature", "feature"), tree("/loose", "loose")]],
      ["/feature", [tree("/repo", "main"), tree("/loose", "loose")]],
    ]),
  );
  assert.deepEqual([...result.keys()], ["/repo"]);
  assert.deepEqual(result.get("/repo").map((entry) => entry.path), ["/loose"]);
});
