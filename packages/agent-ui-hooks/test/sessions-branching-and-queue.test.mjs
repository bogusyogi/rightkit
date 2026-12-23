import { afterEach, beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { nextResponseForkTitle, useSessionBranching } from "@rightkit/agent-ui-hooks/hooks/useSessionBranching";
import { sessionRowsForSearch, sessionSearchSnippetsBySession, visibleSidebarSessions } from "@rightkit/agent-ui-hooks/hooks/useSessionList";
import { useQueuedMessages } from "@rightkit/agent-ui-hooks/hooks/useQueuedMessages";

const config = { url: "http://127.0.0.1:9171", token: "fake-token" };

let realFetch;
let realStorage;
let calls;
let replies;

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
  calls = [];
  replies = [];
  globalThis.fetch = async (input, init) => {
    const request = new Request(input, init);
    const text = await request.text();
    calls.push({ path: new URL(request.url).pathname, body: text ? JSON.parse(text) : undefined });
    return Response.json(replies.shift() ?? {});
  };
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
    api = useHook();
    if (index < steps.length) {
      steps[index](api);
      setIndex(index + 1);
    }
    return null;
  }));
  return api;
}

test("a response fork title advances one numbered sequence", () => {
  assert.equal(nextResponseForkTitle("Fix the bug", ["Fix the bug"]), "Fix the bug (2)");
  assert.equal(nextResponseForkTitle("Fix the bug", ["Fix the bug", "Fix the bug (2)", "Fix the bug (4)"]), "Fix the bug (5)");
  assert.equal(nextResponseForkTitle("Fix the bug (2)", ["Fix the bug", "Fix the bug (2)"]), "Fix the bug (3)");
  assert.equal(nextResponseForkTitle("Plan (2026)", ["Plan (2026)"]), "Plan (2026) (2)");
});

test("a confirmed fork sends the edited title to the daemon", async () => {
  const forked = { id: "fork-1", title: "Fix the bug (2)" };
  replies = [{ session: forked }];
  const opened = [];
  const statuses = [];
  let proposed;
  let request;
  const api = drive(
    () => useSessionBranching({
      config,
      sessionId: "source",
      sessionTitle: "Fix the bug",
      onForked: (session) => opened.push(session),
      onStatus: (status) => statuses.push(status),
    }),
    (value) => value.beginFork(),
    (value) => {
      proposed = value.forkInteraction.title;
      value.setForkTitle("  Fix the bug (2)  ");
    },
    (value) => {
      request = value.confirmFork();
    },
  );
  await request;
  assert.equal(proposed, "Fork of Fix the bug");
  assert.equal(api.interaction, null);
  assert.deepEqual(calls.map((call) => [call.path, call.body.title]), [["/sessions/source/fork", "Fix the bug (2)"]]);
  assert.deepEqual(opened, [forked]);
  assert.equal(statuses.at(-1), "Forked session: Fix the bug (2)");
});

test("a rewind asks the daemon once per turn and returns the last restored text", async () => {
  replies = [{ rewound: true, text: "first prompt" }, { rewound: true, text: "second prompt" }];
  const results = [];
  let request;
  drive(
    () => useSessionBranching({ config, sessionId: "source", onRewound: (result) => results.push(result) }),
    (value) => value.beginRewind("message-2", 2),
    (value) => {
      request = value.confirmRewind();
    },
  );
  await request;
  assert.deepEqual(calls.map((call) => call.path), ["/sessions/source/rewind", "/sessions/source/rewind"]);
  assert.deepEqual(results, [{ sourceSessionId: "source", messageId: "message-2", turns: 2, restoredText: "second prompt" }]);
});

test("confirming a response fork does not fork the whole session", async () => {
  const statuses = [];
  let title;
  let request;
  drive(
    () => useSessionBranching({
      config,
      sessionId: "source",
      sessionTitle: "Fix the bug",
      existingSessionTitles: ["Fix the bug"],
      onStatus: (status) => statuses.push(status),
    }),
    (value) => value.beginResponseFork("assistant-1", 2),
    (value) => {
      title = value.responseForkInteraction.title;
      request = value.confirmFork();
    },
  );
  await request;
  assert.equal(title, "Fix the bug (2)");
  assert.deepEqual(calls, []);
  assert.equal(statuses.at(-1), "Response branching needs a daemon turn-scoped fork endpoint; the whole-session fork was not used");
});

test("fork and rewind are refused without a selected session or while it is working", () => {
  const attempt = (options) => {
    const statuses = [];
    const api = drive(
      () => useSessionBranching({ config, sessionId: "source", onStatus: (status) => statuses.push(status), ...options }),
      (value) => value.beginFork(),
      (value) => value.beginRewind("message-1"),
    );
    assert.equal(api.interaction, null);
    return statuses;
  };
  assert.deepEqual(attempt({ sessionId: null }), ["Select a session before forking", "Select a session before rewinding"]);
  assert.deepEqual(attempt({ isWorking: true }), ["Stop the session before forking", "Stop the session before rewinding"]);
});

const row = (overrides) => ({
  id: "s-live",
  title: "Live refactor",
  model: "model-a",
  workspaceRoot: "/work/project",
  createdAt: "",
  updatedAt: "",
  status: "idle",
  ...overrides,
});
const ids = (rows) => rows.map((item) => item.id);

test("child sessions stay out of the sidebar", () => {
  assert.deepEqual(ids(visibleSidebarSessions([row(), row({ id: "child", parentSessionId: "s-live" })])), ["s-live"]);
});

test("a session without a chat turn stays out of the sidebar", () => {
  const empty = row({ id: "s-empty", hasHistory: false });
  assert.deepEqual(ids(visibleSidebarSessions([empty, row({ hasHistory: true })])), ["s-live"]);
});

test("an external-driver session stays visible before its history flag catches up", () => {
  const driver = row({ id: "s-driver", hasHistory: false, driverKind: "codex" });
  assert.deepEqual(ids(visibleSidebarSessions([driver])), ["s-driver"]);
});

test("transcript hits become rows, keep the live row and expose snippets by session", () => {
  const hits = [
    { sessionId: "s-old", title: "Old audit", snippet: "middleware blocked the output" },
    { sessionId: "s-live", title: "Indexed title", snippet: "plan mentioned middleware" },
  ];
  const live = row();
  const rows = sessionRowsForSearch(hits, [live], "middleware");
  assert.deepEqual(ids(rows), ["s-old", "s-live"]);
  assert.deepEqual([rows[0].title, rows[0].model, rows[0].status], ["Old audit", "history", "dormant"]);
  assert.equal(rows[1], live);
  assert.deepEqual(sessionSearchSnippetsBySession(hits), new Map([
    ["s-old", ["middleware blocked the output"]],
    ["s-live", ["plan mentioned middleware"]],
  ]));
});

test("match markers are stripped from engine snippets", () => {
  const hits = [{ sessionId: "s-old", title: "Old", snippet: "\u0001middleware\u0002 blocked the tool" }];
  assert.deepEqual(sessionSearchSnippetsBySession(hits), new Map([["s-old", ["middleware blocked the tool"]]]));
});

test("a title match is listed when the transcript search misses it", () => {
  assert.deepEqual(ids(sessionRowsForSearch([], [row()], "refactor")), ["s-live"]);
});

test("a queued message returns its references when it is edited", () => {
  const reference = { id: "skill:audit", kind: "skill", destination: "@audit", filename: "Audit" };
  const edited = [];
  const api = drive(
    () => useQueuedMessages({
      config: null,
      sessionId: "session-1",
      isWorking: true,
      hasPendingApproval: false,
      onEditQueuedMessage: (message) => edited.push(message),
      onMessagesChanged: () => {},
      onStatus: () => {},
      onWorking: () => {},
    }),
    (value) => value.queueMessage("revise", [], [reference]),
    (value) => value.editQueued(value.queuedMessages[0].id),
  );
  assert.deepEqual(edited.map((message) => message.references), [[reference]]);
  assert.deepEqual(api.queuedMessages, []);
});
