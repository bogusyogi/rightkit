// What Forward opens: the original message's files go with it.
import test from "node:test";
import assert from "node:assert/strict";
import { composeActions } from "../src/store/actions/compose";

const message = {
  message_id: "m1", from_name: "Sam", from_addr: "sam@example.com", to_addrs: "me@example.com",
  internal_date: 0, is_html: false, body: "see attached", has_attachments: true,
};

async function forward(answer: (command: string, args: Record<string, unknown>) => unknown) {
  const opened: { attachments: unknown[] }[] = [];
  const errors: string[] = [];
  const scope = globalThis as unknown as { window?: unknown };
  const before = scope.window;
  scope.window = {
    __TAURI_INTERNALS__: { invoke: async (command: string, args: Record<string, unknown>) => answer(command, args) },
  };
  const store = {
    openThread: { account_id: "me@example.com", thread_id: "t", subject: "Report" },
    activeAccount: "me@example.com", signature: "", accountSigs: {}, aliasSigs: {},
    openDraft: (draft: { attachments: unknown[] }) => opened.push(draft),
    setErr: (error: string) => errors.push(error),
  };
  try {
    composeActions((() => store) as never).openForward(message as never);
    for (let i = 0; i < 20; i += 1) await new Promise((resolve) => setImmediate(resolve));
  } finally {
    scope.window = before;
  }
  return { opened, errors };
}

const listed = [{ attachment_id: "a1", filename: "report.pdf", mime_type: "application/pdf", size: 3 }];

test("a forward carries the message's files", async () => {
  const { opened } = await forward((command) => {
    if (command === "list_attachments") return listed;
    return { filename: "report.pdf", mime_type: "application/pdf", data_b64: "cGRm" };
  });
  assert.deepEqual(opened[0].attachments, [{ filename: "report.pdf", mimeType: "application/pdf", dataB64: "cGRm" }]);
});

test("a file that cannot be taken along is named, and the forward opens with the rest", async () => {
  const { opened, errors } = await forward((command, args) => {
    if (command === "list_attachments") return [...listed, { ...listed[0], attachment_id: "a2", filename: "big.zip" }];
    if (args.attachmentId === "a2") throw new Error("attachment is too large to preview; download it instead");
    return { filename: "report.pdf", mime_type: "application/pdf", data_b64: "cGRm" };
  });
  assert.equal(opened[0].attachments.length, 1);
  assert.match(errors[0], /big\.zip/);
});
