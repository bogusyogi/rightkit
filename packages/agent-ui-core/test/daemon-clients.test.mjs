import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { getWorkspaceTree, postWorkspaceTreeExpand } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import { resolvePlan, setPermissionMode, stageDiffHunk } from "@rightkit/agent-ui-core/lib/daemon";

let realFetch;
let requests;
let answer;

beforeEach(() => {
  realFetch = globalThis.fetch;
  requests = [];
  answer = () => Response.json({ path: "src", entries: [] });
  globalThis.fetch = async (input, init) => {
    requests.push(new Request(input, init));
    return answer();
  };
});

afterEach(() => {
  globalThis.fetch = realFetch;
});

const config = { url: "http://127.0.0.1:5057/", token: "fake-token" };

test("the workspace tree is read with its root, path and token", async () => {
  assert.equal((await getWorkspaceTree(config, "/root", "src")).path, "src");
  const url = new URL(requests[0].url);
  assert.equal(url.pathname, "/workspace/tree");
  assert.equal(url.searchParams.get("workspaceRoot"), "/root");
  assert.equal(url.searchParams.get("path"), "src");
  assert.equal(requests[0].headers.get("authorization"), "Bearer fake-token");
});

test("a tree expansion posts a JSON body", async () => {
  await postWorkspaceTreeExpand(config, "/root");
  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].headers.get("content-type"), "application/json");
  assert.deepEqual(await requests[0].json(), { workspaceRoot: "/root", path: null });
});

test("a refused tree read throws an error that carries the status", async () => {
  answer = () => new Response("forbidden: secret file", { status: 403 });
  await assert.rejects(getWorkspaceTree(config, "/root"), { status: 403 });
});

const routes = () => requests.map((request) => new URL(request.url).pathname.split("/").at(-1)).sort();

test("a plan approval waits for the mode pick on its way, a rejection does not", async () => {
  let release;
  const held = new Promise((resolve) => { release = resolve; });
  answer = () => (requests.at(-1).url.endsWith("/permission-mode") ? held : Response.json({}));
  const picked = setPermissionMode(config, "plan-held", "ask");
  const approved = resolvePlan(config, "plan-held", "p1", true);
  await resolvePlan(config, "plan-held", "p0", false);
  assert.deepEqual(routes(), ["permission-mode", "resolve-plan"]);
  release(Response.json({}));
  await Promise.all([picked, approved]);
  assert.equal(requests.length, 3);
  assert.deepEqual(await requests.at(-1).json(), { planId: "p1", approved: true });
});

test("a plan approval is not sent when the mode pick fails", async () => {
  answer = () => new Response("no", { status: 500 });
  const picked = setPermissionMode(config, "plan-failed", "ask");
  const approved = resolvePlan(config, "plan-failed", "p1", true);
  await Promise.all([assert.rejects(picked), assert.rejects(approved, /nothing was sent/)]);
  assert.deepEqual(routes(), ["permission-mode"]);
});

test("a diff hunk decision is posted to the session's hunk approval route", async () => {
  answer = () => new Response(null, { status: 204 });
  const body = {
    toolCallId: "tool-7",
    decision: "approve",
    hunkId: "src/example.ts:0",
    hunkIndex: 0,
    filePath: "src/example.ts",
    hunkHeader: "@@ -10,2 +10,2 @@",
    patch: "@@ -10,2 +10,2 @@\n-old\n+new",
  };
  await stageDiffHunk(config, "session 1", body);
  assert.equal(requests.length, 1);
  assert.equal(requests[0].url, "http://127.0.0.1:5057/sessions/session%201/tool-approval/hunks");
  assert.equal(requests[0].method, "POST");
  assert.equal(requests[0].headers.get("authorization"), "Bearer fake-token");
  assert.equal(requests[0].headers.get("content-type"), "application/json");
  assert.deepEqual(await requests[0].json(), body);
});
