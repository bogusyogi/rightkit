// A conversation whose later reply is from another sender than the first message.
import test from "node:test";
import assert from "node:assert/strict";
import { openThreadAction } from "../src/store/actions/mail/openThread";
import { imagesShownFor } from "../src/lib/imageTrust";

const message = (id: string, from: string, over: Record<string, unknown> = {}) => ({
  message_id: id, from_name: from, from_addr: from, reply_to: null, to_addrs: "me@example.com",
  body: "", is_html: false, has_attachments: false, draft: false, unread: false, ...over,
});

test("a later reply is judged by its own sender: its images and its trust warning", async () => {
  const state: Record<string, unknown> = {
    imagePolicy: false,
    senderImageTrust: { "friend@example.com": "show", "tracker@example.com": "block" },
    domainImageTrust: {},
    expandAll: false,
    threads: [],
    results: [],
    loadSendAs: async () => {},
  };
  const get = () => new Proxy(state, {
    get: (target, key: string) =>
      key in target || !key.startsWith("set")
        ? target[key]
        : (value: unknown) => {
            const field = key[3].toLowerCase() + key.slice(4);
            target[field] = typeof value === "function" ? (value as (prev: unknown) => unknown)(target[field]) : value;
          },
  });
  const thread = [message("m1", "friend@example.com"), message("m2", "tracker@example.com")];
  const scope = globalThis as unknown as { window?: unknown };
  const before = scope.window;
  scope.window = {
    __TAURI_INTERNALS__: {
      invoke: async (command: string, args: { fromAddr?: string }) => {
        if (command === "get_thread") return thread;
        if (command === "trust_check") {
          return args.fromAddr === "tracker@example.com"
            ? { level: "danger", findings: [{ level: "danger", message: "looks like phishing" }] }
            : { level: "info", findings: [] };
        }
        return [];
      },
    },
  };
  try {
    await openThreadAction(get as never, { account_id: "me@example.com", thread_id: "t", subject: "Hi", unread: false } as never);
    for (let i = 0; i < 20; i += 1) await new Promise((resolve) => setImmediate(resolve));
  } finally {
    scope.window = before;
  }
  assert.equal(imagesShownFor(state as never, "friend@example.com"), true);
  assert.equal(imagesShownFor(state as never, "tracker@example.com"), false);
  assert.equal((state.trustReport as { level: string }).level, "danger");
});

test("every received message is checked, also one claiming the account's address; sent mail is not", async () => {
  const thread = [
    message("m1", "sam@example.com", { body: "raw-ip link" }),
    message("m2", "sam@example.com"),
    message("m3", "me@example.com", { body: "sent", sent: true }),
    message("m4", "me@example.com", { body: "forged" }),
  ];
  const checked: string[] = [];
  const state: Record<string, unknown> = { threads: [], results: [], loadSendAs: async () => {} };
  const get = () => new Proxy(state, {
    get: (target, key: string) =>
      key in target || !key.startsWith("set")
        ? target[key]
        : (value: unknown) => {
            const field = key[3].toLowerCase() + key.slice(4);
            target[field] = typeof value === "function" ? (value as (prev: unknown) => unknown)(target[field]) : value;
          },
  });
  const scope = globalThis as unknown as { window?: unknown };
  const before = scope.window;
  scope.window = {
    __TAURI_INTERNALS__: {
      invoke: async (command: string, args: { bodyHtml?: string }) => {
        if (command === "get_thread") return thread;
        if (command !== "trust_check") return [];
        checked.push(args.bodyHtml ?? "");
        const bad = args.bodyHtml === "raw-ip link";
        return { level: bad ? "warn" : "info", findings: bad ? [{ level: "warn", message: "link to an address" }] : [] };
      },
    },
  };
  try {
    await openThreadAction(get as never, { account_id: "me@example.com", thread_id: "t", subject: "Hi", unread: false } as never);
    for (let i = 0; i < 20; i += 1) await new Promise((resolve) => setImmediate(resolve));
  } finally {
    scope.window = before;
  }
  assert.deepEqual(checked, ["forged", "", "raw-ip link"]);
  assert.equal((state.trustReport as { level: string }).level, "warn");
});
