// The saved item: trimming, the omitted user name, and the secrets an edit must not lose.
import { test } from "node:test";
import assert from "node:assert/strict";
import { buildItemDraft, type ItemDraftInput } from "./draft.js";

const input: ItemDraftInput = { collection: "new", kind: "login", title: "  Name  ", username: "   ", origins: "https://example.com/a", secrets: { password: "" } };
const item = { id: "i1", collection: "own", fields: { note: "n" }, secretFields: ["password", "totp"] };

test("a new item is trimmed, has no empty user name and no empty secret", () => {
  assert.deepEqual(buildItemDraft(input), {
    ok: true,
    draft: { collection: "new", kind: "login", title: "Name", origins: ["https://example.com"], fields: {}, secrets: {} },
    keepSecrets: [],
  });
});

test("an edit keeps every secret that was not replaced, its fields and its collection", () => {
  const kept = buildItemDraft({ ...input, item });
  assert.ok(kept.ok);
  assert.deepEqual(kept.keepSecrets, ["password", "totp"]);
  assert.equal(kept.draft.collection, "own");
  assert.deepEqual(kept.draft.fields, { note: "n" });

  const replaced = buildItemDraft({ ...input, item, username: " u ", secrets: { password: "synthetic" } });
  assert.ok(replaced.ok);
  assert.deepEqual(replaced.keepSecrets, ["totp"]);
  assert.deepEqual(replaced.draft.secrets, { password: "synthetic" });
  assert.equal(replaced.draft.username, "u");
});

test("a refused origin builds nothing", () => {
  assert.deepEqual(buildItemDraft({ ...input, item, origins: "http://example.com" }), { ok: false });
});
