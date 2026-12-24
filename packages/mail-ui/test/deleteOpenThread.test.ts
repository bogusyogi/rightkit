// What Delete on the open conversation asks the backend to do.
import test from "node:test";
import assert from "node:assert/strict";
import { mailActions } from "../src/store/actions/mail";

const settle = async () => { for (let i = 0; i < 20; i += 1) await new Promise((resolve) => setImmediate(resolve)); };

async function deleteOpen(state: Record<string, unknown>) {
  const asked: [string, Record<string, unknown>][] = [];
  const scope = globalThis as unknown as { window?: unknown };
  const before = scope.window;
  scope.window = {
    __TAURI_INTERNALS__: {
      invoke: async (command: string, args: Record<string, unknown>) => {
        asked.push([command, args]);
        if (command === "bulk_action") return [{ account_id: "a", thread_id: "t", add: ["TRASH"], remove: ["INBOX"] }];
        return 0;
      },
    },
  };
  const nothing = () => undefined;
  const store: Record<string, unknown> = {
    openThread: { account_id: "a", thread_id: "t", subject: "Hello" },
    folder: "inbox", query: "", searchHere: false, activeLabel: null, activeAccount: "a",
    threads: [], results: [], unreadOnly: false, sortMode: "newest", undo: null,
    setThreads: nothing, setResults: nothing, setCounts: nothing, setDraftCount: nothing, setErr: nothing,
    setReloadKey: nothing, setSearchRun: nothing, setOpenThread: nothing, loadThreads: async () => undefined,
    clearUndo: nothing, showUndo: nothing, ...state,
  };
  try {
    mailActions((() => store) as never).actOnOpen("trash");
    await settle();
  } finally {
    scope.window = before;
  }
  return asked.filter(([command]) => command === "bulk_action" || command === "delete_drafts")
    .map(([command, args]) => [command, args.action]);
}

test("a received conversation with a half-written reply goes to Trash; the reply is not deleted", async () => {
  assert.deepEqual(
    await deleteOpen({ openLabels: ["INBOX", "DRAFT"], threadMsgs: [{ draft: false }, { draft: true }] }),
    [["bulk_action", "trash"]],
  );
});

test("a conversation still loading is never discarded", async () => {
  assert.deepEqual(await deleteOpen({ openLabels: ["DRAFT"], threadMsgs: [] }), [["bulk_action", "trash"]]);
});

test("a thread of drafts alone is discarded", async () => {
  assert.deepEqual(await deleteOpen({ openLabels: ["DRAFT"], threadMsgs: [{ draft: true }] }), [["delete_drafts", undefined]]);
});

test("one trashed message does not stop the rest of the conversation from being deleted", async () => {
  const open = { openLabels: ["INBOX", "TRASH"], threadMsgs: [{ draft: false }, { draft: false }] };
  assert.deepEqual(await deleteOpen(open), [["bulk_action", "trash"]]);
  assert.deepEqual(await deleteOpen({ ...open, folder: "trash" }), []);
});
