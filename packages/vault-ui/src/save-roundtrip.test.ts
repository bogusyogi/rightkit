import { test } from "node:test";
import assert from "node:assert/strict";
import { CLIPBOARD_CLEAR_MS, createSecretClipboard, type ConcealedClipboard, type TextClipboard } from "./clipboard.js";
import { createEngineCall, EngineError } from "./engine.js";
import { createVaultClient, type ItemDraft, type ItemSummary, type VaultCommand } from "./vault.js";

const draft: ItemDraft = {
  collection: "col_synthetic",
  kind: "login",
  title: "Synthetic login",
  username: "tester@example.invalid",
  origins: ["https://login.example.invalid"],
  fields: {},
  secrets: { password: "synthetic-value" },
};

test("a save sends the draft as vault.save and reads the engine's answer", async () => {
  const sent: { cmd: VaultCommand; input: Record<string, unknown> }[] = [];
  const answer = { kind: "login", title: "Synthetic login", username: "tester@example.invalid", revision: 1 };
  const vault = createVaultClient(createEngineCall<VaultCommand>(async (cmd, input) => {
    sent.push({ cmd, input });
    return answer;
  }));
  const saved: ItemSummary = await vault.save(draft);
  assert.deepEqual(sent, [{ cmd: "vault.save", input: { ...draft } }]);
  assert.equal(saved.title, answer.title);
  assert.equal(saved.revision, answer.revision);
});

test("a save the host rejects with a `code: words` string is an EngineError with that code", async () => {
  const vault = createVaultClient(createEngineCall<VaultCommand>(() => Promise.reject("vault_io: synthetic refusal")));
  await assert.rejects(vault.save(draft), (e: unknown) => e instanceof EngineError && e.code === "vault_io");
});

test("a copied secret is cleared after 30 seconds when no time is given", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let board = "";
  const concealed: ConcealedClipboard = {
    copy: async (value) => { board = value; },
    clear: async () => { board = ""; return true; },
  };
  const text: TextClipboard = { writeText: async () => undefined, readText: async () => "" };
  const clip = createSecretClipboard({ text, concealed });
  assert.equal(CLIPBOARD_CLEAR_MS, 30_000);
  await clip.copySecret("synthetic");
  t.mock.timers.tick(29_999);
  await Promise.resolve();
  assert.equal(board, "synthetic");
  t.mock.timers.tick(1);
  await Promise.resolve();
  assert.equal(board, "");
});
