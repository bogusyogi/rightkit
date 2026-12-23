import { test } from "node:test";
import assert from "node:assert/strict";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
  clear: () => values.clear(),
};
const { usePermissionsStore } = await import("../dist/state/permissionsStore.js");
delete globalThis.localStorage;

const config = { url: "http://127.0.0.1:1", token: "token" };
const json = (body) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
const noop = () => {};

/** Answers requests from `answer`; requests matching `held` wait until `release()`. */
async function withFetch(held, answer, run) {
  const original = globalThis.fetch;
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  globalThis.fetch = async (input) => {
    const url = String(input?.url ?? input);
    if (url.includes(held)) await gate;
    return json(answer(url));
  };
  try {
    await run(release);
  } finally {
    globalThis.fetch = original;
  }
}

test("a stale trust response is ignored after the workspace changes", async () => {
  const trust = (url) => url.includes("repo-a")
    ? { workspaceRoot: "/repo-a", trust: "trusted", trusted: true, requiresTrust: false }
    : { workspaceRoot: "/repo-b", trust: "sandboxed", trusted: false, requiresTrust: false };
  await withFetch("repo-a", trust, async (release) => {
    usePermissionsStore.getState().resetWorkspaceTrust();
    const first = usePermissionsStore.getState().loadWorkspaceTrust(config, "/repo-a", noop);
    await usePermissionsStore.getState().loadWorkspaceTrust(config, "/repo-b", noop);
    release();
    await first;
    assert.equal(usePermissionsStore.getState().workspaceTrust.workspaceRoot, "/repo-b");
    assert.equal(usePermissionsStore.getState().workspaceTrust.trust, "sandboxed");
    assert.equal(usePermissionsStore.getState().workspaceTrustRoot, "/repo-b");
  });
});

test("resetting clears a pending trust change", () => {
  usePermissionsStore.setState({ workspaceTrustPending: "locked" });
  usePermissionsStore.getState().resetWorkspaceTrust();
  assert.equal(usePermissionsStore.getState().workspaceTrustPending, null);
});

test("a stale live-rule response is ignored after the selected session changes", async () => {
  const rules = (url) => ({
    rules: [{ index: 0, pattern: url.includes("session-a") ? "session-a-tool" : "session-b-tool", effect: "allow", source: "session" }],
  });
  await withFetch("session-a", rules, async (release) => {
    const first = usePermissionsStore.getState().loadRules(config, "session-a", noop);
    await usePermissionsStore.getState().loadRules(config, "session-b", noop);
    release();
    await first;
    assert.deepEqual(usePermissionsStore.getState().rules, [
      { index: 0, pattern: "session-b-tool", effect: "allow", source: "session" },
    ]);
  });
});
