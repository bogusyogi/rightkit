// The editor hooks against a real HTTP server: CRLF files, refused saves, files that stop being text.
import { after, afterEach, before, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>", { url: "http://localhost/" });
for (const [key, value] of Object.entries({
  window: dom.window,
  document: dom.window.document,
  localStorage: dom.window.localStorage,
  IS_REACT_ACT_ENVIRONMENT: true,
})) {
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
}

const { act, createElement } = await import("react");
const { createRoot } = await import("react-dom/client");
const { useEditorBuffer } = await import("@rightkit/agent-ui-hooks/hooks/useEditorBuffer");
const { useMemoryFiles } = await import("@rightkit/agent-ui-hooks/hooks/useMemoryFiles");
const { __resetEditorBuffers } = await import("@rightkit/agent-ui-core/state/editorBufferStore");

let kind;
let refuse;
const server = createServer((request, response) => {
  const send = (status, body) => {
    response.writeHead(status, { "content-type": "application/json", "access-control-allow-origin": "*" });
    response.end(JSON.stringify(body));
  };
  if (request.method === "PUT") return send(refuse, { error: "not a text file" });
  return send(200, {
    workspaceRoot: "/repo", path: "CLAUDE.md", kind, sizeBytes: 8, modifiedAt: "now", fingerprint: "same",
    content: kind === "file" ? "one\r\ntwo" : null, permission: "0644", truncated: false, reason: null,
  });
});
let config;
let root;
let api;

before(async () => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  config = { url: `http://127.0.0.1:${server.address().port}`, token: "fake-token" };
});
after(() => {
  server.closeAllConnections();
  server.close();
});
beforeEach(() => {
  __resetEditorBuffers();
  kind = "file";
  refuse = 415;
});
afterEach(async () => act(async () => root.unmount()));

async function open(useHook) {
  root = createRoot(dom.window.document.getElementById("root"));
  const Probe = () => {
    api = useHook();
    return null;
  };
  await act(async () => root.render(createElement(Probe)));
  for (let turn = 0; turn < 500 && api.content !== "one\r\ntwo"; turn += 1) {
    await act(async () => new Promise((resolve) => setTimeout(resolve, 10)));
  }
  assert.equal(api.content, "one\r\ntwo");
}

const editor = () => useEditorBuffer({ config, workspaceRoot: "/repo", path: "CLAUDE.md" });

test("an edit keeps CRLF line ends, and undoing it by hand is unmodified", async () => {
  await open(editor);
  await act(async () => api.setContent("one\ntwo\nthree"));
  assert.equal(api.content, "one\r\ntwo\r\nthree");
  await act(async () => api.setContent("one\ntwo"));
  assert.equal(api.dirty, false);
});

test("the memory draft keeps CRLF line ends too", async () => {
  await open(() => useMemoryFiles(config, "/repo"));
  await act(async () => api.edit("one\ntwo"));
  assert.equal(api.dirty, false);
  await act(async () => api.edit("one\nTWO"));
  assert.equal(api.content, "one\r\nTWO");
});

test("a refused save keeps its reason until the next edit", async () => {
  await open(editor);
  await act(async () => api.setContent("mine"));
  await act(async () => { await api.save(); });
  assert.equal(api.status, "error");
  assert.match(api.reason, /415/);
  assert.equal(api.saveFailed, true);
  await act(async () => api.setContent("mine again"));
  assert.equal(api.saveFailed, false);
  assert.equal(api.status, "ready");
  assert.equal(api.reason, null);
});

test("a re-read that is no longer text is flagged while a draft is open", async () => {
  await open(editor);
  await act(async () => api.setContent("mine"));
  kind = "binary";
  await act(async () => api.refresh());
  assert.equal(api.status, "stale");
  assert.equal(api.content, "mine");
});
