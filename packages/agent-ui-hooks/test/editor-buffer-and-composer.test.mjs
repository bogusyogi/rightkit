import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useEditorBuffer } from "@rightkit/agent-ui-hooks/hooks/useEditorBuffer";
import { useComposerEditorProjection } from "@rightkit/agent-ui-hooks/hooks/useComposerEditorProjection";
import { useChatTimelineScroll } from "@rightkit/agent-ui-hooks/hooks/useChatTimelineScroll";
import { getEditorBuffer, useEditorBufferStore, __resetEditorBuffers } from "@rightkit/agent-ui-core/state/editorBufferStore";

const config = { url: "http://127.0.0.1:5057", token: "fake-token" };
const file = (content, fingerprint) => ({
  workspaceRoot: "/repo",
  path: "src/App.tsx",
  kind: "file",
  sizeBytes: content.length,
  modifiedAt: null,
  fingerprint,
  content,
  permission: "0644",
  truncated: false,
  reason: null,
});

let realFetch;
let realStorage;
let reads;
let puts;

beforeEach(() => {
  __resetEditorBuffers();
  realStorage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const stored = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key) => stored.get(key) ?? null,
      setItem: (key, value) => stored.set(key, String(value)),
      removeItem: (key) => stored.delete(key),
    },
  });
  realFetch = globalThis.fetch;
  reads = [];
  puts = [];
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    if (request.method === "PUT") {
      puts.push(JSON.parse(await request.text()));
      return Response.json({ ok: true, path: "src/App.tsx", fingerprint: "fp-2", sizeBytes: 5, modifiedAt: null });
    }
    return Response.json(reads.shift());
  };
});

afterEach(() => {
  globalThis.fetch = realFetch;
  if (realStorage) Object.defineProperty(globalThis, "localStorage", realStorage);
  else delete globalThis.localStorage;
  __resetEditorBuffers();
});

function mount(useHook) {
  let api;
  renderToStaticMarkup(createElement(function Probe() {
    api = useHook();
    return null;
  }));
  return api;
}

function openBuffer() {
  const api = mount(() => useEditorBuffer({ config, bufferId: "tab-1", workspaceRoot: "/repo", path: "src/App.tsx" }));
  useEditorBufferStore.getState().ensureBuffer("tab-1", "/repo", "src/App.tsx");
  return api;
}

test("daemon content loads into the named buffer and keeps its view state", async () => {
  reads = [file("hello", "fp-1")];
  const api = openBuffer();
  await api.refresh();
  api.setViewState({ cursorLine: 2, cursorColumn: 3 });
  const buffer = getEditorBuffer("tab-1");
  assert.equal(buffer.content, "hello");
  assert.equal(buffer.loaded, true);
  assert.equal(buffer.dirty, false);
  assert.deepEqual(buffer.viewState, { cursorLine: 2, cursorColumn: 3 });
});

test("a changed fingerprint is flagged without overwriting a dirty draft until it is reloaded", async () => {
  reads = [file("disk-1", "fp-1"), file("disk-2", "fp-2")];
  const api = openBuffer();
  await api.refresh();
  api.setContent("my-draft");
  await api.refresh();
  assert.equal(getEditorBuffer("tab-1").externalChanged, true);
  assert.equal(getEditorBuffer("tab-1").content, "my-draft");
  assert.equal(getEditorBuffer("tab-1").remoteConflict.content, "disk-2");
  await api.reloadExternal();
  assert.equal(getEditorBuffer("tab-1").content, "disk-2");
  assert.equal(getEditorBuffer("tab-1").dirty, false);
});

test("a save sends the observed fingerprint and adopts the saved one", async () => {
  reads = [file("disk-1", "fp-1"), file("draft", "fp-2")];
  const api = openBuffer();
  await api.refresh();
  api.setContent("draft");
  assert.equal((await api.save()).kind, "saved");
  assert.deepEqual(puts.map((body) => [body.workspaceRoot, body.path, body.content, body.expectedFingerprint]), [
    ["/repo", "src/App.tsx", "draft", "fp-1"],
  ]);
  assert.equal(getEditorBuffer("tab-1").dirty, false);
  assert.equal(getEditorBuffer("tab-1").response.fingerprint, "fp-2");
});

test("an Enter that confirms an input method does not reach the caller", () => {
  const seen = [];
  const api = mount(() => useComposerEditorProjection({
    value: "",
    onChange: () => {},
    onKeyDown: (event) => {
      seen.push(event.id);
      return true;
    },
  }));
  const press = (id, nativeEvent) => {
    let prevented = false;
    api.handlers.onKeyDown({ id, key: "Enter", nativeEvent, preventDefault: () => { prevented = true; } });
    return prevented;
  };
  assert.equal(press("composing", { isComposing: true }), false);
  assert.equal(press("legacy", { keyCode: 229 }), false);
  assert.equal(press("plain", { keyCode: 13 }), true);
  assert.deepEqual(seen, ["plain"]);
});

const timeline = () => useChatTimelineScroll({
  currentSessionId: "session-1",
  currentSessionKey: "session-1:1",
  sessionMessageCount: 2,
  composerOverlayHeight: 120,
  lastUserMessageId: null,
});

test("a chat timeline starts pinned to the end", () => {
  const api = mount(timeline);
  assert.equal(api.isPinned, true);
  assert.equal(api.userOwnsScroll, false);
});

test("manual navigation claims the viewport", () => {
  const api = mount(() => {
    const [moved, setMoved] = useState(false);
    const value = timeline();
    if (!moved) {
      value.onManualNavigation();
      setMoved(true);
    }
    return value;
  });
  assert.equal(api.userOwnsScroll, true);
  assert.equal(api.isFollowingProgrammatically, false);
});
