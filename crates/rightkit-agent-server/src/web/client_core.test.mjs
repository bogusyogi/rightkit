import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import "./client_core.js";

test("live text does not move the resume position", () => {
  const { streamChanges } = globalThis.createAgentWebClient({});
  const view = { lastSeq: 4, live: true, liveReasoning: false, tool: () => null };
  const moved = (event) => streamChanges(view, event).some((change) => change.type === "seq");
  for (const $kind of ["assistantDelta", "toolOutputDelta", "toolArgumentsPartial", "persistenceFailed", "streamResyncRequired"]) {
    assert.equal(moved({ $kind, seq: 5 }), false, $kind);
  }
  assert.equal(moved({ $kind: "toolCallStarted", seq: 5 }), true);
});

const core = () => globalThis.createAgentWebClient({});

test("a guest writes nothing, stops nothing and lists no sessions", async () => {
  const { canWrite, canStop, listSessions } = core();
  assert.equal(canWrite(null), true);
  assert.equal(canWrite({ canApprove: true }), false);
  assert.equal(canStop(null, true), true);
  assert.equal(canStop(null, false), false);
  assert.equal(canStop({}, true), false);
  assert.equal(await listSessions({}), null);
});

test("a card takes its first outcome only", () => {
  const { settleFirst } = core();
  const card = {};
  assert.equal(settleFirst(card), true);
  assert.equal(settleFirst(card), false);
  assert.equal(settleFirst(undefined), false);
});

test("the folder field keeps what is there, else takes the first listed folder", () => {
  const { defaultWorkspace } = core();
  const rows = [{ workspaceRoot: "" }, { workspaceRoot: "/a" }, { workspaceRoot: "/b" }];
  assert.equal(defaultWorkspace("/typed", rows), "/typed");
  assert.equal(defaultWorkspace("", rows), "/a");
  assert.equal(defaultWorkspace("", []), "");
});

test("usage leaves out what was not reported", () => {
  const { usageParts } = core();
  const words = (percent) => percent + "%";
  assert.deepEqual(usageParts({ costUsd: 0.5, contextPercent: 12.34 }, words), ["$0.5000", "12.3%"]);
  assert.deepEqual(usageParts({ costUsd: null, contextPercent: null }, words), []);
});

test("slash commands check the mode and need a session to fork or compact", async () => {
  const { runSlash } = core();
  const commands = { mode: "", fork: "", compact: "" };
  const calls = [];
  const host = {
    session: () => null,
    modes: () => ["", "plan", "ask"],
    usage: (name) => calls.push("usage " + name),
    showMode: (mode) => calls.push("show " + mode),
    done: (name) => calls.push("done " + name),
    failed: (name) => calls.push("failed " + name),
  };
  for (const text of ["/mode", "/mode bypass", "/mode ask", "/fork", "/compact"]) assert.equal(await runSlash(text, commands, host), true, text);
  assert.equal(await runSlash("/unknown", commands, host), false);
  assert.deepEqual(calls, ["usage mode", "usage mode", "show ask"]);
});

test("the file browser falls back to the typed folder", () => {
  const { browseRoot } = core();
  assert.equal(browseRoot({ workspaceRoot: "/s" }, " /typed "), "/s");
  assert.equal(browseRoot({}, " /typed "), "/typed");
  assert.equal(browseRoot(null, ""), "");
});

test("a failed mode pick puts the earlier mode back in the picker", async (t) => {
  const realFetch = globalThis.fetch;
  t.after(() => { globalThis.fetch = realFetch; });
  globalThis.fetch = async () => new Response("no", { status: 500 });
  const { pickMode } = globalThis.createAgentWebClient({ token: () => "t" });
  const session = { id: "s1", permissionMode: "ask" };
  const shown = [];
  const failed = [];
  await pickMode({ session: () => session, sessions: () => [], showMode: (mode) => shown.push(mode), failed: (name) => failed.push(name) }, "plan");
  assert.deepEqual(shown, ["ask"]);
  assert.deepEqual(failed, ["mode"]);
});
test("output follows the bottom only when the reader is near it", () => {
  const { keepAtBottom } = core();
  const view = { scrollHeight: 1000, scrollTop: 521, clientHeight: 400 };
  const grow = () => { view.scrollHeight += 100; };
  keepAtBottom(view, grow);
  assert.equal(view.scrollTop, 1100);
  view.scrollTop = 620;
  keepAtBottom(view, grow);
  assert.equal(view.scrollTop, 620);
});

test("a card's controls come back only when its answer is refused", async () => {
  const { answerCard } = core();
  const calls = [];
  const card = (send) => ({
    lock: (on) => calls.push("lock " + on),
    send,
    settled: () => calls.push("settled"),
    failed: (error) => calls.push("failed " + error.message),
  });
  await answerCard(card(async () => {}));
  await answerCard(card(async () => { throw new Error("no"); }));
  assert.deepEqual(calls, ["lock true", "settled", "lock true", "lock false", "failed no"]);
});

test("stream events draw each card once and settle it once", () => {
  const { pageState, handleEvent } = core();
  const calls = [];
  const page = {
    history: pageState(),
    tool: (call) => (calls.push("tool " + call.id), { id: call.id }),
    toolOutput: (card, text) => calls.push("output " + card.id + " " + text),
    toolDone: (card, failed) => calls.push("done " + card.id + " " + failed),
    approval: ({ call }) => (calls.push("approval " + call.id), { id: call.id }),
    approvalSettled: (card, outcome) => calls.push("settled " + card.id + " " + outcome),
  };
  const send = (event) => handleEvent(page, event);
  send({ $kind: "toolCallStarted", seq: 1, call: { id: "a" } });
  send({ $kind: "toolCallStarted", seq: 2, call: { id: "a" } });
  send({ $kind: "toolApprovalRequested", seq: 3, call: { id: "a" } });
  send({ $kind: "toolApprovalRequested", seq: 4, call: { id: "a" } });
  send({ $kind: "toolOutputDelta", seq: 4, callId: "a", text: "one" });
  send({ $kind: "toolResultAdded", seq: 5, result: { toolCallId: "a", summary: "one" } });
  send({ $kind: "toolApprovalResolved", seq: 6, toolCallId: "a", approved: false });
  assert.deepEqual(calls, ["tool a", "approval a", "output a one", "done a false", "settled a approved"]);
  assert.equal(page.history.lastSeq, 6);
});

test("a file without text is named by the host, a cut one is marked", () => {
  const { fileText } = core();
  const words = { truncated: " [cut]", unreadable: (file) => file.kind };
  assert.equal(fileText({ content: "a" }, words), "a");
  assert.equal(fileText({ content: "a", truncated: true }, words), "a [cut]");
  assert.equal(fileText({ kind: "binary" }, words), "binary");
});

test("with no folder there is nothing to browse, and no one to stop", async () => {
  const { pageState, browseAt, stopTurn } = core();
  assert.equal(browseAt(pageState(), "  ", ""), null);
  await stopTurn({ session: () => null, failed: () => assert.fail("nothing was sent") });
});

test("a new transcript forgets the old one and a drawn node joins its turn", () => {
  const { pageState, resetTranscript, appendNode } = core();
  const history = pageState();
  history.turn = { createdAt: 1, nodes: [] };
  const drawn = [];
  const view = { scrollHeight: 0, scrollTop: 0, clientHeight: 0, append: (node) => drawn.push(node) };
  assert.equal(appendNode(history, view, "a"), "a");
  assert.deepEqual([drawn, history.turn.nodes], [["a"], ["a"]]);
  history.approvals.set("t", {});
  history.lastSeq = 9;
  resetTranscript(history);
  assert.deepEqual([history.turn, history.lastSeq, history.approvals.size], [null, 0, 0]);
});

test("a busy turn can be stopped and worded only by one who may write", () => {
  const { pageState, setBusy } = core();
  const shown = [];
  const page = { history: pageState(), showBusy: (busy, can) => shown.push([busy, can.stoppable, can.writable]) };
  setBusy(page, true);
  setBusy(page, false);
  page.history.guest = { canApprove: true };
  setBusy(page, true);
  assert.deepEqual(shown, [[true, true, true], [false, false, true], [true, false, false]]);
});

test("questions and plans settle once", () => {
  const { pageState, settleQuestion, settlePlan } = core();
  const calls = [];
  const page = {
    history: pageState(),
    questionSettled: (card) => calls.push("question " + card.id),
    planSettled: (card, outcome) => calls.push("plan " + card.id + " " + outcome),
  };
  page.history.questions.set("q", { id: "q" });
  page.history.plan = { id: "p" };
  settleQuestion(page, "q");
  settleQuestion(page, "q");
  settleQuestion(page, "unknown");
  settlePlan(page, "approved");
  settlePlan(page, "decided");
  assert.deepEqual(calls, ["question q", "plan p approved"]);
});

test("a message opens a turn and live text is added to one node", () => {
  const { pageState, handleEvent } = core();
  const nodes = [];
  const page = {
    history: pageState(),
    userMessage: () => {},
    showBusy: () => {},
    startLive: () => { nodes.push({ text: "" }); return nodes.at(-1); },
    appendText: (node, text) => { node.text += text; },
  };
  handleEvent(page, { $kind: "userMessageSubmitted", seq: 1, createdAt: 7 });
  handleEvent(page, { $kind: "assistantDelta", seq: 1, text: "Hel" });
  handleEvent(page, { $kind: "assistantDelta", seq: 1, text: "lo" });
  assert.deepEqual(nodes, [{ text: "Hello" }]);
  assert.equal(page.history.turn.createdAt, 7);
});

test("opening a session knows its row, who may write and whether a turn runs", () => {
  const { pageState, openingOf } = core();
  const history = pageState();
  history.sessions = [{ id: "a", turnActive: true }];
  assert.deepEqual(openingOf(history, "a"), { current: history.sessions[0], readOnly: false, busy: true });
  history.guest = { sessionId: "b" };
  assert.deepEqual(openingOf(history, "b"), { current: { id: "b" }, readOnly: true, busy: false });
});

test("a guest is given its one session, anyone else lists first", async () => {
  const { pageState, admit, refreshSessions } = core();
  const history = pageState();
  assert.deepEqual(admit(history, { guest: null, sessions: null, open: null }), { guest: null, list: true, open: null });
  assert.equal(history.guest, null);
  const guest = { sessionId: "s" };
  assert.deepEqual(admit(history, { guest, sessions: [{ id: "s" }], open: "s" }), { guest, list: false, open: "s" });
  assert.deepEqual([history.guest, history.sessions], [guest, [{ id: "s" }]]);
  await refreshSessions({ history, showSessions: () => assert.fail("a guest lists nothing") });
});

test("a refused sign-in is told apart, and an ended session forgets its token", () => {
  const { pageState, signInFailure, endSession } = core();
  assert.deepEqual(signInFailure({ status: 401 }, true), { refused: true, kept: true });
  assert.deepEqual(signInFailure({ status: 500 }, false), { refused: false, kept: false });
  const history = Object.assign(pageState(), { token: "w_1" });
  let ended = 0;
  endSession({ history, sessionEnded: () => { ended += 1; } });
  assert.deepEqual([history.token, ended], [null, 1]);
});

// Node has no page to resolve a relative address against, so these requests fail for real.
test("a request that cannot reach the daemon is reported by the flow that made it", async () => {
  const { pageState, signInWith, stopTurn, browseAt } = globalThis.createAgentWebClient({ token: () => "t" });
  const history = pageState();
  const told = [];
  await signInWith({ history, signInFailed: (_, how) => told.push(how) }, "t", true);
  await stopTurn({ session: () => ({ id: "s" }), failed: (name) => told.push(name) });
  assert.deepEqual(told, [{ refused: false, kept: true }, "stop"]);
  history.current = { workspaceRoot: "/w" };
  const at = browseAt(history, "", "a/b");
  assert.deepEqual([at.location, at.parent, history.filesPath], ["a/b", "a", "a/b"]);
  await assert.rejects(at.tree);
});

test("Enter sends, not with Shift and not while composing", () => {
  const { sendsOnKey } = core();
  const press = (key, held = {}) => sendsOnKey({ key, shiftKey: false, isComposing: false, ...held });
  assert.equal(press("Enter"), true);
  assert.equal(press("Enter", { shiftKey: true }), false);
  assert.equal(press("Enter", { isComposing: true }), false);
  assert.equal(press("a"), false);
});

test("a tool card is drawn once, takes output and is finished before its summary is added", () => {
  const { pageState, applyChange } = core();
  const calls = [];
  const page = {
    history: pageState(),
    tool: (call) => (calls.push("draw " + call.id), { id: call.id }),
    toolOutput: (card, text) => calls.push("output " + card.id + " " + text),
    toolDone: (card, failed) => calls.push("done " + card.id + " " + failed),
  };
  applyChange(page, { type: "tool", call: { id: "a" } });
  applyChange(page, { type: "tool", call: { id: "a" } });
  assert.equal(page.history.tools.get("a").hasOutput, false);
  applyChange(page, { type: "toolOutput", id: "a", text: "" });
  assert.equal(page.history.tools.get("a").hasOutput, false);
  applyChange(page, { type: "toolOutput", id: "a", text: "one" });
  assert.equal(page.history.tools.get("a").hasOutput, true);
  applyChange(page, { type: "toolDone", id: "a", failed: true, output: null });
  applyChange(page, { type: "toolDone", id: "a", failed: false, output: "sum" });
  assert.deepEqual(calls, ["draw a", "output a ", "output a one", "done a true", "done a false", "output a sum"]);
});

test("an approval card is kept under its call and settled once", () => {
  const { pageState, applyChange } = core();
  const calls = [];
  const page = {
    history: pageState(),
    approval: ({ call }) => ({ id: call.id }),
    approvalSettled: (card, outcome) => calls.push(card.id + " " + outcome),
  };
  applyChange(page, { type: "approvalSettled", id: "a", outcome: "approved" });
  applyChange(page, { type: "approval", call: { id: "a" } });
  assert.deepEqual(page.history.approvals.get("a"), { id: "a" });
  applyChange(page, { type: "approvalSettled", id: "a", outcome: "denied" });
  applyChange(page, { type: "approvalSettled", id: "a", outcome: "approved" });
  assert.deepEqual(calls, ["a denied"]);
});

// The flows below run against a real server on this machine. Node has no page, so the test gives the
// client one: an address that relative requests resolve against, its history and its visibility.
async function onPage(t, routes, address = "/web") {
  const requests = [];
  const server = createServer((request, response) => {
    const path = request.url.split("?")[0];
    requests.push(request.method + " " + path);
    if (path.endsWith("/events")) {
      response.writeHead(200, { "Content-Type": "text/event-stream" });
      response.flushHeaders();
      return;
    }
    const [status, body] = routes[request.method + " " + path] || [404, {}];
    response.writeHead(status, { "Content-Type": "application/json" });
    response.end(JSON.stringify(body));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const base = `http://127.0.0.1:${server.address().port}`;
  const names = ["fetch", "location", "history", "document", "sessionStorage", "setInterval"];
  const before = new Map(names.map((name) => [name, Object.getOwnPropertyDescriptor(globalThis, name)]));
  const { fetch: realFetch, setInterval: realInterval } = globalThis;
  const location = new URL(address, base);
  const kept = new Map();
  const page = {
    sessionStorage: { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => kept.set(key, value) },
    fetch: (path, init) => realFetch(new URL(path, base), init),
    location,
    history: { replaceState: (_, __, url) => { location.href = new URL(url, location.href).href; } },
    document: Object.assign(new EventTarget(), { hidden: false }),
    setInterval: (run, every) => realInterval(run, every).unref(),
  };
  for (const name of names) Object.defineProperty(globalThis, name, { value: page[name], configurable: true, writable: true });
  t.after(() => {
    for (const [name, descriptor] of before) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
    server.closeAllConnections();
    server.close();
  });
  return { requests, location, document: page.document };
}

function hostPage(t, client) {
  const calls = [];
  const history = client.pageState();
  t.after(() => history.stream && history.stream.abort());
  const said = (name) => (...args) => calls.push([name, ...args].join(" "));
  const page = {
    history,
    sharedTitle: "shared",
    cleared: said("cleared"),
    opened: (session, { readOnly }) => calls.push(`opened ${session.id} ${readOnly}`),
    showBusy: (busy) => calls.push("busy " + busy),
    focusPrompt: said("focus"),
    reconnecting: () => {},
    streamEnded: () => {},
    signedIn: said("signedIn"),
    showSessions: (sessions) => calls.push("sessions " + sessions.map((s) => s.id)),
    guestEntered: (_, canApprove) => calls.push("guest " + canApprove),
    sessionCreated: said("created"),
    signInNeeded: said("signInNeeded"),
    signInFailed: (_, how) => calls.push(`failed ${how.refused} ${how.kept}`),
    sessionEnded: said("sessionEnded"),
  };
  return { page, calls };
}

const clientFor = (history) => globalThis.createAgentWebClient({ tokenKey: "test.token", token: () => history().token });

function signedInPage(t) {
  let page;
  const client = clientFor(() => page.history);
  const host = hostPage(t, client);
  page = host.page;
  return { client, ...host };
}

test("opening a session leaves the old stream, clears, shows, then follows", async (t) => {
  const { requests, location } = await onPage(t, {});
  const { client, page, calls } = signedInPage(t);
  page.history.sessions = [{ id: "a" }, { id: "b" }];
  client.openSession(page, "a");
  const first = page.history.stream;
  page.history.lastSeq = 5;
  calls.length = 0;
  client.openSession(page, "b");
  assert.equal(first.signal.aborted, true);
  assert.equal(page.history.lastSeq, 0);
  assert.deepEqual(calls, ["cleared", "opened b false", "busy false", "focus"]);
  assert.equal(location.searchParams.get("session"), "b");
  while (!requests.includes("GET /sessions/b/events")) await new Promise((resolve) => setImmediate(resolve));
});

test("signing in lists an owner's sessions before opening the named one", async (t) => {
  await onPage(t, { "GET /guest/whoami": [200, {}], "GET /sessions": [200, [{ id: "a" }]] }, "/web?session=a");
  const { client, page, calls } = signedInPage(t);
  await client.enter(page, "t");
  assert.deepEqual(calls.filter((call) => !call.startsWith("busy")), ["signedIn", "sessions a", "cleared", "opened a false", "focus"]);
});

test("a guest opens its one session and lists nothing", async (t) => {
  const { requests } = await onPage(t, { "GET /guest/whoami": [200, { guest: true, sessionId: "s", canApprove: false }] });
  const { client, page, calls } = signedInPage(t);
  await client.enter(page, "t");
  assert.deepEqual(calls.filter((call) => !call.startsWith("busy")), ["signedIn", "guest false", "cleared", "opened s true"]);
  assert.equal(requests.includes("GET /sessions"), false);
});

test("starting without a token asks for one", async (t) => {
  const { requests } = await onPage(t, {});
  const { client, page, calls } = signedInPage(t);
  client.start(page);
  assert.deepEqual(calls, ["signInNeeded"]);
  assert.deepEqual(requests, []);
});

test("starting with a linked token signs in, and a refused renewal ends the session", async (t) => {
  const { document, location } = await onPage(t, {
    "GET /guest/whoami": [200, {}],
    "GET /sessions": [200, []],
    "POST /web/credential/renew": [401, {}],
  }, "/web#token=w_1");
  const { client, page, calls } = signedInPage(t);
  client.start(page);
  assert.equal(location.hash, "");
  while (!calls.includes("sessions ")) await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(calls, ["signedIn", "sessions "]);
  document.dispatchEvent(new Event("visibilitychange"));
  while (!calls.includes("sessionEnded")) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(page.history.token, null);
});

test("a new session is created, listed, then opened", async (t) => {
  const { requests } = await onPage(t, { "POST /sessions": [200, { id: "n" }], "GET /sessions": [200, [{ id: "n" }]] });
  const { client, page, calls } = signedInPage(t);
  await client.startSession(page, { title: "x", workspaceRoot: "/w" });
  assert.deepEqual(calls.filter((call) => !call.startsWith("busy")), ["created", "sessions n", "cleared", "opened n false", "focus"]);
  assert.deepEqual(requests.slice(0, 2), ["POST /sessions", "GET /sessions"]);
});

test("a session the daemon refuses to create leaves the form and the open session alone", async (t) => {
  await onPage(t, { "POST /sessions": [500, {}] });
  const { client, page, calls } = signedInPage(t);
  await assert.rejects(client.startSession(page, { title: "x", workspaceRoot: "/w" }));
  assert.deepEqual(calls, []);
});

test("a session that fails to open at sign-in goes back to sign-in", async (t) => {
  await onPage(t, { "GET /guest/whoami": [200, {}], "GET /sessions": [200, [{ id: "a" }]] }, "/web?session=a");
  const { client, page, calls } = signedInPage(t);
  page.opened = () => { throw new Error("cannot draw"); };
  await client.signInWith(page, "t", true);
  assert.deepEqual(calls, ["signedIn", "sessions a", "cleared", "failed false true"]);
});
