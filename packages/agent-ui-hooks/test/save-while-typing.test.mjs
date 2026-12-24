// A real HTTP server with a slow save, and typing while the save runs.
import { after, afterEach, before, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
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
const { getEditorBuffer, __resetEditorBuffers } = await import("@rightkit/agent-ui-core/state/editorBufferStore");

const hash = (text) => createHash("sha256").update(text).digest("hex");
let disk;
let otherDisk;
let holdPut;
let holdGet;
let putArrived;
let afterPut;
let failReads;

const server = createServer(async (request, response) => {
  const send = (status, body) => {
    response.writeHead(status, { "content-type": "application/json" });
    response.end(JSON.stringify(body));
  };
  if (request.method === "PUT") {
    let raw = "";
    for await (const chunk of request) raw += chunk;
    const body = JSON.parse(raw);
    putArrived();
    await holdPut;
    if (body.expectedFingerprint !== hash(disk)) return send(409, { error: "the file changed" });
    disk = body.content;
    const saved = { ok: true, path: body.path, fingerprint: hash(disk), sizeBytes: disk.length, modifiedAt: "now" };
    afterPut();
    return send(200, saved);
  }
  if (failReads) return send(500, { error: "no" });
  const other = decodeURIComponent(request.url).includes("/other");
  const root_ = other ? "/other" : "/repo";
  const text = other ? otherDisk : disk;
  await holdGet;
  return send(200, {
    workspaceRoot: root_, path: "CLAUDE.md", kind: "file", sizeBytes: text.length, modifiedAt: "now",
    fingerprint: hash(text), content: text, permission: "0644", truncated: false, reason: null,
  });
});

let config;
let root;
let render;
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
  disk = "opened";
  otherDisk = "other folder";
  folder = "/repo";
  holdPut = Promise.resolve();
  holdGet = Promise.resolve();
  putArrived = () => {};
  afterPut = () => {};
  failReads = false;
});
afterEach(async () => act(async () => root.unmount()));

async function until(check) {
  for (let turn = 0; turn < 500; turn += 1) {
    if (check()) return;
    await act(async () => new Promise((resolve) => setTimeout(resolve, 10)));
  }
  assert.fail(`never true: ${check}`);
}

async function open(useHook) {
  root = createRoot(dom.window.document.getElementById("root"));
  const Probe = () => {
    api = useHook();
    return null;
  };
  render = () => act(async () => root.render(createElement(Probe)));
  await render();
  await until(() => api.content === "opened");
}

/** Saves, and types `typed` once the request has reached the server but before it answers. */
async function typeDuringSave(type, typed) {
  let release;
  holdPut = new Promise((resolve) => { release = resolve; });
  const arrived = new Promise((resolve) => { putArrived = resolve; });
  let outcome;
  let saving;
  await act(async () => {
    saving = api.save().then((value) => { outcome = value; });
    await arrived;
  });
  await act(async () => type(typed));
  await act(async () => {
    release();
    await saving;
  });
  return outcome;
}

const editor = () => useEditorBuffer({ config, bufferId: "tab", workspaceRoot: "/repo", path: "CLAUDE.md" });
let folder;
const memory = () => useMemoryFiles(config, folder);

test("the editor keeps what is typed while a save runs, and saves it next", async () => {
  await open(editor);
  await act(async () => api.setContent("first"));
  assert.equal((await typeDuringSave((text) => api.setContent(text), "first and more")).kind, "saved");
  assert.equal(disk, "first");
  assert.equal(api.content, "first and more");
  assert.equal(api.dirty, true);
  assert.equal(getEditorBuffer("tab").baselineContent, "first");
  await act(async () => { assert.equal((await api.save()).kind, "saved"); });
  assert.equal(disk, "first and more");
  assert.equal(api.dirty, false);
});

test("the editor keeps what is typed when the read after the save fails", async () => {
  await open(editor);
  await act(async () => api.setContent("first"));
  afterPut = () => { failReads = true; };
  await typeDuringSave((text) => api.setContent(text), "first and more");
  afterPut = () => {};
  assert.equal(api.content, "first and more");
  assert.equal(api.dirty, true);
  failReads = false;
  await act(async () => { assert.equal((await api.save()).kind, "saved"); });
  assert.equal(disk, "first and more");
});

test("a file someone else wrote right after the save is a conflict, not a lost draft", async () => {
  await open(editor);
  await act(async () => api.setContent("first"));
  afterPut = () => { disk = "someone else"; afterPut = () => {}; };
  await typeDuringSave((text) => api.setContent(text), "first and more");
  assert.equal(api.status, "stale");
  assert.equal(api.content, "first and more");
  assert.equal(api.remoteConflict.content, "someone else");
});

test("a refused save shows the file as it is now, and keeping the draft lets it save", async () => {
  await open(editor);
  await act(async () => api.setContent("mine"));
  disk = "someone else";
  await act(async () => { assert.equal((await api.save()).kind, "stale"); });
  assert.equal(api.remoteConflict.content, "someone else");
  assert.equal(api.content, "mine");
  await act(async () => api.keepLocal());
  assert.equal(api.status, "ready");
  assert.equal(api.dirty, true);
  await act(async () => { assert.equal((await api.save()).kind, "saved"); });
  assert.equal(disk, "mine");
});

test("the memory file keeps what is typed while a save runs, and saves it next", async () => {
  await open(memory);
  await act(async () => api.edit("first"));
  assert.equal((await typeDuringSave((text) => api.edit(text), "first and more")).kind, "saved");
  assert.equal(disk, "first");
  assert.equal(api.content, "first and more");
  assert.equal(api.dirty, true);
  await act(async () => { assert.equal((await api.save()).kind, "saved"); });
  assert.equal(disk, "first and more");
  assert.equal(api.dirty, false);
});

test("a second save sent before the first answers is no conflict", async () => {
  for (const [hook, type] of [[editor, (text) => api.setContent(text)], [memory, (text) => api.edit(text)]]) {
    disk = "opened";
    __resetEditorBuffers();
    await open(hook);
    await act(async () => type("one"));
    let release;
    holdPut = new Promise((resolve) => { release = resolve; });
    let first;
    let second;
    await act(async () => { first = api.save(); });
    await act(async () => type("one two"));
    await act(async () => { second = api.save(); });
    await act(async () => {
      release();
      assert.deepEqual([(await first).kind, (await second).kind], ["saved", "saved"]);
    });
    assert.equal(disk, "one two");
    assert.equal(api.dirty, false);
    assert.equal(api.remoteConflict, null);
    if (hook === editor) await act(async () => root.unmount());
  }
});

test("the answer to a save does not land in another folder's memory file", async () => {
  await open(memory);
  await act(async () => api.edit("first"));
  let release;
  holdPut = new Promise((resolve) => { release = resolve; });
  let saving;
  await act(async () => { saving = api.save(); });
  folder = "/other";
  await render();
  await act(async () => {
    release();
    await saving;
  });
  await until(() => api.content === "other folder");
  assert.equal(api.status, "ready");
  assert.equal(disk, "first");
});

test("typing while the memory file is read again is a conflict when the file changed", async () => {
  await open(memory);
  disk = "someone else";
  let release;
  holdGet = new Promise((resolve) => { release = resolve; });
  let reading;
  await act(async () => { reading = api.reRead(); });
  await act(async () => api.edit("opened and more"));
  await act(async () => {
    release();
    await reading;
  });
  assert.equal(api.content, "opened and more");
  assert.equal(api.status, "stale");
  assert.equal(api.remoteConflict.content, "someone else");
});

test("keeping the memory draft replaces only the version that was shown", async () => {
  await open(memory);
  await act(async () => api.edit("mine"));
  disk = "someone else";
  await act(async () => { assert.equal((await api.save()).kind, "stale"); });
  disk = "a third version";
  await act(async () => api.keepLocal());
  await act(async () => { assert.equal((await api.save()).kind, "stale"); });
  assert.equal(disk, "a third version");
  assert.equal(api.remoteConflict.content, "a third version");
  await act(async () => api.keepLocal());
  await act(async () => { assert.equal((await api.save()).kind, "saved"); });
  assert.equal(disk, "mine");
});

test("a queued save never replaces what someone else wrote after the first one", async () => {
  for (const [hook, type] of [[editor, (text) => api.setContent(text)], [memory, (text) => api.edit(text)]]) {
    disk = "opened";
    __resetEditorBuffers();
    await open(hook);
    await act(async () => type("one"));
    let release;
    holdPut = new Promise((resolve) => { release = resolve; });
    afterPut = () => { disk = "someone else"; afterPut = () => {}; };
    let first;
    let second;
    await act(async () => { first = api.save(); });
    await act(async () => { second = api.save(); });
    await act(async () => {
      release();
      assert.deepEqual([(await first).kind, (await second).kind], ["saved", "stale"]);
    });
    assert.equal(disk, "someone else");
    assert.equal(api.remoteConflict.content, "someone else");
    if (hook === editor) await act(async () => root.unmount());
  }
});

test("a memory draft typed back to the opened text still meets a changed file as a conflict", async () => {
  await open(memory);
  await act(async () => api.edit("opened!"));
  await act(async () => api.edit("opened"));
  disk = "someone else";
  await act(async () => api.reload());
  await until(() => api.status === "stale");
  assert.equal(api.remoteConflict.content, "someone else");
  assert.equal(api.content, "opened");
});
