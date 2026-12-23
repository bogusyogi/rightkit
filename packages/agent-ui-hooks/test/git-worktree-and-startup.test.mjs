import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { applyGitIndexMutation, useGitStatusProjection } from "@rightkit/agent-ui-hooks";
import { useWorktreeProjection } from "@rightkit/agent-ui-hooks/hooks/useWorktreeProjection";
import { useWorkspaceStartupProjection } from "@rightkit/agent-ui-hooks/hooks/useWorkspaceStartupProjection";

const config = { url: "http://127.0.0.1:5057", token: "fake-token" };

let realFetch;
let calls;
let reply;

beforeEach(() => {
  realFetch = globalThis.fetch;
  calls = [];
  reply = () => ({ exitCode: 0 });
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    const text = await request.text();
    const call = { method: request.method, path: new URL(request.url).pathname, body: text ? JSON.parse(text) : undefined };
    calls.push(call);
    return Response.json(await reply(call));
  };
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

function mount(useHook) {
  let api;
  renderToStaticMarkup(createElement(function Probe() {
    api = useHook();
    return null;
  }));
  return api;
}

const settle = () => new Promise((resolve) => setImmediate(resolve));

test("staging changes the projected entry without mutating the input", () => {
  const initial = {
    workspaceRoot: "/repo",
    entries: [{ path: "src/a.ts", staged: false, unstaged: true }],
  };
  const next = applyGitIndexMutation(initial, "stage", ["src/a.ts"]);
  assert.deepEqual(next.entries[0], { path: "src/a.ts", staged: true, unstaged: false });
  assert.deepEqual(initial.entries[0], { path: "src/a.ts", staged: false, unstaged: true });
});

test("index changes reach the daemon one at a time in order", async () => {
  let release;
  const held = new Promise((resolve) => {
    release = resolve;
  });
  reply = (call) => (call.method === "POST" ? held : { exitCode: 0 });
  mount(() => {
    const [done, setDone] = useState(false);
    const api = useGitStatusProjection({ config, workspaceRoot: "/repo", loadStatus: async () => null });
    if (!done) {
      api.stage(["src/a.ts"]);
      api.unstage(["src/b.ts"]);
      setDone(true);
    }
    return api;
  });
  for (let turn = 0; turn < 20 && calls.length < 1; turn += 1) await settle();
  for (let turn = 0; turn < 5; turn += 1) await settle();
  assert.deepEqual(calls, [{ method: "POST", path: "/delivery/stage", body: { workspaceRoot: "/repo", paths: ["src/a.ts"] } }]);
  release({ exitCode: 0 });
  for (let turn = 0; turn < 20 && calls.length < 2; turn += 1) await settle();
  assert.deepEqual(calls[1], { method: "DELETE", path: "/delivery/stage", body: { workspaceRoot: "/repo", paths: ["src/b.ts"] } });
});

test("creating and removing a worktree go to the daemon and are each followed by a listing", async () => {
  reply = (call) => (call.method === "POST"
    ? { exitCode: 0, path: "/repo-feature", branch: "feature" }
    : { exitCode: 0, stdoutTail: "" });
  const project = { id: "project-1", path: "/repo" };
  const api = mount(() => useWorktreeProjection({ config, project }));
  const created = await api.create({ branch: "feature" });
  assert.equal(created.path, "/repo-feature");
  await api.remove(created, { force: true });
  assert.deepEqual(calls.map((call) => `${call.method} ${call.path}`), [
    "POST /delivery/worktree",
    "GET /delivery/worktrees",
    "DELETE /delivery/worktree",
    "GET /delivery/worktrees",
  ]);
  assert.equal(calls[0].body.branch, "feature");
  assert.deepEqual([calls[2].body.path, calls[2].body.force], ["/repo-feature", true]);
});

test("a workspace whose startup is already ready is prepared at once", async () => {
  const client = {
    prepare: async (root) => ({ root, fingerprint: "abc", state: "ready", approved: true, commands: [] }),
  };
  const api = mount(() => useWorkspaceStartupProjection({ config, client }));
  assert.equal(await api.prepareWorkspaceStartup("/repo"), true);
});
