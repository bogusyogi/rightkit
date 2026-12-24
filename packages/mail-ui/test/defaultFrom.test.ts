// New message in an account other than the one "Default From" was chosen in.
import test from "node:test";
import assert from "node:assert/strict";
import { composeActions } from "../src/store/actions/compose";

test("an account does not send from, or sign as, another account", async () => {
  const scope = globalThis as unknown as { window?: unknown };
  const before = scope.window;
  scope.window = {
    __TAURI_INTERNALS__: { invoke: async () => [{ email: "b@example.com", name: "", is_default: true }] },
  };
  const opened: { from: string; body: string }[] = [];
  const state: Record<string, unknown> = {
    activeAccount: "b@example.com",
    defaultAlias: "a@example.com",
    signature: "Sig B",
    accountSigs: { "a@example.com": "Sig A", "b@example.com": "Sig B" },
    aliasSigs: {},
    openDraft: (draft: { from: string; body: string }) => opened.push(draft),
  };
  const actions = composeActions((() => state) as never);
  state.sigFor = actions.sigFor;
  try {
    actions.openCompose();
    actions.openCompose();
    for (let i = 0; i < 10; i += 1) await new Promise((resolve) => setImmediate(resolve));
  } finally {
    scope.window = before;
  }
  assert.equal(opened.length, 1);
  assert.equal(opened[0].from, "b@example.com");
  assert.ok(opened[0].body.includes("Sig B"));
  assert.ok(!opened[0].body.includes("Sig A"));
});
