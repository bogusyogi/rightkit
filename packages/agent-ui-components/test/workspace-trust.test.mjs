import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";

const values = new Map();
globalThis.localStorage = {
  getItem: (key) => values.get(key) ?? null,
  setItem: (key, value) => values.set(key, String(value)),
  removeItem: (key) => values.delete(key),
  clear: () => values.clear(),
};
const { usePermissionsStore } = await import("../dist/state/permissionsStore.js");
const { default: WorkspaceTrustGate } = await import("@rightkit/agent-ui-core/components/app/WorkspaceTrustGate");
const { WorkspaceStartupPanel } = await import("../dist/components/WorkspaceStartupPanel.js");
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

const gate = (pending) => renderToStaticMarkup(h(WorkspaceTrustGate, {
  workspaceRoot: "/repo",
  trust: { workspaceRoot: "/repo", trust: "sandboxed", trusted: false, requiresTrust: true },
  pending,
  onSetWorkspaceTrust: noop,
}));

test("the trust prompt names the folder and offers trust, sandbox and lock", () => {
  const html = gate(null);
  assert.ok(html.includes("/repo"));
  assert.ok(html.includes('data-testid="workspace-trust-gate"'));
  for (const label of [">Trust</button>", ">Sandbox</button>", ">Lock</button>"]) assert.ok(html.includes(label), label);
});

test("every trust button is disabled while a change is pending", () => {
  const html = gate("trusted");
  assert.equal((html.match(/disabled=""/g) ?? []).length, 3);
  assert.ok(html.includes("Saving…"));
});

test("trust buttons are enabled when nothing is pending", () => {
  assert.ok(!gate(null).includes('disabled=""'));
});

const startup = {
  output: "install failed",
  entry: {
    root: "/repo",
    fingerprint: "abc",
    state: "approval_required",
    approved: false,
    commands: [{ id: "deps", label: "Install dependencies", required: true, state: "idle" }],
  },
};
const panel = (props) => renderToStaticMarkup(h(WorkspaceStartupPanel, props));

test("startup commands ask for approval before they run", () => {
  const html = panel({ startup, onApprove: noop, onContinue: noop });
  for (const text of ["Review Workspace Startup", "Install dependencies", 'role="dialog"', "Approve and run", "Skip startup"]) {
    assert.ok(html.includes(text), text);
  }
});

test("a failed startup offers retry and keeps the command output", () => {
  const html = panel({
    startup: {
      ...startup,
      output: "command exited 1",
      entry: { ...startup.entry, state: "failed", approved: true, reason: "command exited 1", commands: [{ ...startup.entry.commands[0], state: "failed" }] },
    },
    onRetry: noop,
    onContinue: noop,
  });
  for (const text of ["Workspace Startup Failed", "Retry startup", "command exited 1"]) assert.ok(html.includes(text), text);
  assert.ok(!html.includes(">Continue<"));
});

test("a running startup shows progress, not optional flags", () => {
  const html = panel({
    startup: {
      ...startup,
      output: "",
      entry: {
        ...startup.entry,
        state: "running",
        approved: true,
        commands: [
          { id: "aethon-devshell", label: "Prepare environment", required: false, state: "running" },
          { ...startup.entry.commands[0], state: "idle" },
        ],
      },
    },
  });
  for (const text of ["Prepare environment", "checking dev shell", "waiting"]) assert.ok(html.includes(text), text);
  assert.ok(!html.includes("optional"));
});

test("no startup panel before a startup entry exists", () => {
  assert.equal(panel({ startup: null }), "");
});
