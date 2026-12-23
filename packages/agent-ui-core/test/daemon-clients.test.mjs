import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { getWorkspaceTree, postWorkspaceTreeExpand } from "@rightkit/agent-ui-core/lib/daemon/workspace-files";
import { stageDiffHunk } from "@rightkit/agent-ui-core/lib/daemon";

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
