import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MEMORY_PATH, useMemoryFiles } from "@rightkit/agent-ui-hooks/hooks/useMemoryFiles";
import { useWorkspaceContextSwitch } from "@rightkit/agent-ui-hooks/hooks/useWorkspaceContextSwitch";
import { useProjectRecentsStore } from "@rightkit/agent-ui-core/state/projectRecentsStore";
import { useWorkspaceStore } from "@rightkit/agent-ui-core/state/workspaceStore";

const config = { url: "http://127.0.0.1:5057", token: "fake-token" };

let realFetch;
let realStorage;
let urls;

beforeEach(() => {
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
  urls = [];
  globalThis.fetch = async (input, init) => {
    urls.push(new URL(new Request(input, init).url));
    return Response.json({ kind: "file", content: "initial", fingerprint: "fp-1" });
  };
  useProjectRecentsStore.getState().clear();
  useWorkspaceStore.getState().resetForWorkspace("");
});

afterEach(() => {
  globalThis.fetch = realFetch;
  if (realStorage) Object.defineProperty(globalThis, "localStorage", realStorage);
  else delete globalThis.localStorage;
});

function drive(useHook, ...steps) {
  let api;
  renderToStaticMarkup(createElement(function Probe() {
    const [index, setIndex] = useState(0);
    api = useHook(index);
    if (index < steps.length) {
      steps[index](api);
      setIndex(index + 1);
    }
    return null;
  }));
  return api;
}

test("memory editing reads only the project-root memory file", async () => {
  assert.equal(MEMORY_PATH, "CLAUDE.md");
  await drive(() => useMemoryFiles(config, "/work/a")).refresh();
  assert.deepEqual(urls.map((url) => [url.pathname, url.searchParams.get("path")]), [["/workspace/file", "CLAUDE.md"]]);
});

test("keeping the local draft preserves it and re-reads the file", () => {
  const api = drive(
    () => useMemoryFiles(config, "/work/a"),
    (value) => value.edit("local draft"),
    (value) => void value.keepLocal(),
  );
  assert.equal(api.content, "local draft");
  assert.equal(api.dirty, true);
  assert.equal(urls.length, 1);
});

test("a dirty draft stays bound to its workspace and cannot be saved into another", async () => {
  let saved;
  const api = drive(
    (index) => useMemoryFiles(config, index === 0 ? "/work/a" : "/work/b"),
    (value) => value.edit("workspace A draft"),
    (value) => {
      saved = value.save();
    },
  );
  assert.equal(api.workspaceMismatch, true);
  assert.equal(api.draftWorkspaceRoot, "/work/a");
  assert.deepEqual(await saved, {
    kind: "unsupported",
    reason: "Draft belongs to another workspace. Switch back or re-read before saving.",
  });
  assert.equal(urls.length, 0);
});

function switcher(options) {
  const changes = [];
  const api = drive(() => useWorkspaceContextSwitch({
    activeSessionIdRef: { current: null },
    workspaceRoot: "",
    onWorkspaceChange: (root) => changes.push(root),
    ...options,
  }));
  return { api, changes };
}

test("a draft workspace is staged, normalized and recorded as recent", async () => {
  const { api, changes } = switcher();
  assert.deepEqual(await api.changeWorkspace("C:\\Work\\Demo\\"), { kind: "staged", workspaceRoot: "C:/Work/Demo" });
  assert.deepEqual(changes, ["C:/Work/Demo"]);
  assert.equal(useWorkspaceStore.getState().workspaceRoot, "C:/Work/Demo");
  assert.equal(useProjectRecentsStore.getState().activePath, "C:/Work/Demo");
});

test("a draft resolution that arrives after a session is focused is ignored", async () => {
  let resolve;
  const activeSessionIdRef = { current: null };
  const { api, changes } = switcher({
    activeSessionIdRef,
    resolveDraftWorkspace: () => new Promise((done) => {
      resolve = done;
    }),
  });
  const request = api.changeWorkspace("/stale");
  activeSessionIdRef.current = "session-now-focused";
  resolve({ workspaceRoot: "/normalized", branch: "main" });
  assert.equal((await request).kind, "ignored");
  assert.deepEqual(changes, ["/stale"]);
  assert.equal(useWorkspaceStore.getState().workspaceRoot, "/stale");
});

test("an older live-session switch cannot overwrite a newer one", async () => {
  const resolvers = [];
  const { api, changes } = switcher({
    activeSessionIdRef: { current: "session-1" },
    workspaceRoot: "/current",
    setSessionWorkspace: () => new Promise((done) => resolvers.push(done)),
  });
  const first = api.changeWorkspace("/first");
  const second = api.changeWorkspace("/second");
  resolvers[0]({ workspaceRoot: "/normalized-first" });
  assert.deepEqual(await first, { kind: "ignored", reason: "stale-request" });
  assert.deepEqual(changes, []);
  resolvers[1]({ workspaceRoot: "/normalized-second" });
  await second;
  assert.deepEqual(changes, ["/normalized-second"]);
});

test("an active session is not switched when the daemon offers no way to", async () => {
  const reasons = [];
  const { api, changes } = switcher({
    activeSessionIdRef: { current: "session-1" },
    onUnavailable: (reason) => reasons.push(reason),
  });
  const reason = "The daemon does not expose session workspace switching yet";
  assert.deepEqual(await api.changeWorkspace("/other"), { kind: "unavailable", reason });
  assert.deepEqual(reasons, [reason]);
  assert.deepEqual(changes, []);
});
