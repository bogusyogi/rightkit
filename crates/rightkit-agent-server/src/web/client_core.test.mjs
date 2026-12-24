import { test } from "node:test";
import assert from "node:assert/strict";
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
