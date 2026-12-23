import test from "node:test";
import assert from "node:assert/strict";

const replies = new Map<string, (value: unknown) => void>();
Object.assign(globalThis, {
  window: Object.assign(globalThis, {
    __TAURI_INTERNALS__: {
      invoke: (cmd: string, args: { accountId?: string } = {}) =>
        new Promise((resolve) => replies.set(`${cmd} ${args.accountId}`, resolve)),
    },
  }),
});

test("a late reply for another account does not replace the open draft's addresses and groups", async () => {
  const { composeActions } = await import("../src/store/actions/compose");
  const held: { aliases: unknown[]; groups: unknown[] } = { aliases: [], groups: [] };
  const state = {
    activeAccount: "a@example.com",
    accountSigs: {},
    aliasSigs: {},
    setAliases: (list: unknown[]) => { held.aliases = list; },
    setComposeGroups: (list: unknown[]) => { held.groups = list; },
  };
  const { loadAliases } = composeActions((() => state) as never);
  const answer = (account: string) => {
    for (const [key, resolve] of replies) {
      if (key === `list_aliases ${account}`) resolve([{ email: account, name: "", is_default: true }]);
      if (key === `list_contact_groups ${account}`) resolve([{ resource_name: account, name: account }]);
    }
  };
  const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

  loadAliases("a@example.com");
  loadAliases("b@example.com");
  await settle();
  answer("b@example.com");
  await settle();
  answer("a@example.com");
  await settle();
  assert.deepEqual(held.aliases, [{ email: "b@example.com", name: "", is_default: true }]);
  assert.deepEqual(held.groups, [{ resource_name: "b@example.com", name: "b@example.com" }]);
});
