import { test } from "node:test";
import assert from "node:assert/strict";
import { createSendClient } from "../dist/client.js";
import { createSendSession } from "../dist/session.js";
import { SendPanelView, defaultWords } from "../dist/SendPanel.js";

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeSnapshot(overrides = {}) {
  return {
    product: "TestSend",
    alias: "Desk",
    fingerprint: "fp-self",
    port: 53317,
    saveDir: "/tmp/inbox",
    devices: [],
    incoming: [],
    transfers: [],
    warnings: [],
    localNetwork: "granted",
    scanning: false,
    ...overrides,
  };
}

function collectElements(node, predicate, out = []) {
  if (!node || typeof node !== "object") return out;
  if (Array.isArray(node)) {
    for (const item of node) collectElements(item, predicate, out);
    return out;
  }
  if (predicate(node)) out.push(node);
  if (node.props && node.props.children !== undefined) {
    collectElements(node.props.children, predicate, out);
  }
  return out;
}

test("out-of-order reloads never overwrite a newer snapshot", async () => {
  const firstSnap = deferred();
  const secondSnap = deferred();
  let calls = 0;

  const client = createSendClient(async (command) => {
    if (command === "snapshot") {
      calls += 1;
      return calls === 1 ? firstSnap.promise : secondSnap.promise;
    }
    if (command === "trustList") return [];
    if (command === "trustDefault") return "ask";
    return undefined;
  });

  const session = createSendSession(client);
  const older = session.reload();
  const newer = session.reload();

  secondSnap.resolve(makeSnapshot({ alias: "Newer", incoming: [] }));
  await newer;
  assert.equal(session.getState().snapshot?.alias, "Newer");

  firstSnap.resolve(
    makeSnapshot({
      alias: "Stale",
      incoming: [
        {
          id: "req-1",
          from: "OldSender",
          deviceModel: null,
          fingerprint: "fp-1",
          ip: "127.0.0.1",
          fileCount: 1,
          totalBytes: 10,
          isMessage: true,
          preview: "hi",
          files: [],
          verified: true,
        },
      ],
    }),
  );
  await older;

  assert.equal(session.getState().snapshot?.alias, "Newer");
  assert.equal(session.getState().snapshot?.incoming.length, 0);
});

test("switching clients ignores pending reads and stops old commands from reloading the new client", async () => {
  const readA = deferred();
  const cmdA = deferred();
  let reloadsA = 0;
  let reloadsB = 0;

  const clientA = createSendClient(async (command) => {
    if (command === "snapshot") {
      reloadsA += 1;
      return readA.promise;
    }
    if (command === "trustList") return [];
    if (command === "trustDefault") return "ask";
    if (command === "refresh") return cmdA.promise;
    return undefined;
  });

  const clientB = createSendClient(async (command) => {
    if (command === "snapshot") {
      reloadsB += 1;
      return makeSnapshot({ alias: "ClientB" });
    }
    if (command === "trustList") return [];
    if (command === "trustDefault") return "deny";
    return undefined;
  });

  const session = createSendSession(clientA);
  const pendingReadA = session.reload(clientA);
  const pendingCmdA = session.run((c) => c.refresh(), clientA);

  session.setClient(clientB);
  assert.equal(session.getState().snapshot, null);
  await session.reload(clientB);
  assert.equal(session.getState().snapshot?.alias, "ClientB");
  assert.equal(session.getState().defaultState, "deny");
  assert.equal(reloadsB, 1);

  // Old read from clientA finishes after client switch: must be ignored.
  readA.resolve(makeSnapshot({ alias: "ClientA" }));
  await pendingReadA;
  assert.equal(session.getState().snapshot?.alias, "ClientB");

  // Old command from clientA finishes after client switch: must not trigger a reload on clientB or clientA.
  cmdA.resolve(undefined);
  await pendingCmdA;
  assert.equal(reloadsA, 1);
  assert.equal(reloadsB, 1);
  assert.equal(session.getState().snapshot?.alias, "ClientB");

  // Calling reload with stale clientA reference is a no-op.
  await session.reload(clientA);
  assert.equal(reloadsA, 1);
});

test("initial read failure shows alert and retry button, and successful retry clears the error", async () => {
  let failRead = true;
  const client = createSendClient(async (command) => {
    if (command === "snapshot") {
      if (failRead) throw { code: "service_offline" };
      return makeSnapshot({ alias: "Recovered" });
    }
    if (command === "trustList") return [];
    if (command === "trustDefault") return "ask";
    return undefined;
  });

  const session = createSendSession(client);

  // Before effects run: loading state keeps aria-busy="true".
  const loadingTree = SendPanelView({
    ...session.getState(),
    run: (action) => session.run(action),
    reload: () => session.reload(),
    words: defaultWords,
  });
  assert.equal(loadingTree.props["aria-busy"], "true");

  // Initial read fails.
  await session.reload();
  assert.equal(session.getState().snapshot, null);
  assert.deepEqual(session.getState().error, { code: "service_offline" });

  // Panel renders error alert and retry button instead of an empty busy div.
  const errorTree = SendPanelView({
    ...session.getState(),
    run: (action) => session.run(action),
    reload: () => session.reload(),
    words: defaultWords,
  });
  assert.equal(errorTree.props["aria-busy"], undefined);
  const alerts = collectElements(errorTree, (el) => el.props?.role === "alert");
  assert.equal(alerts.length, 1);
  assert.equal(alerts[0].props.children, "service offline");

  const buttons = collectElements(errorTree, (el) => el.type === "button");
  assert.equal(buttons.length, 1);
  assert.equal(buttons[0].props.children, defaultWords.refresh);

  // Retry succeeds and clears read error cleanly.
  failRead = false;
  buttons[0].props.onClick();
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(session.getState().snapshot?.alias, "Recovered");
  assert.equal(session.getState().error, null);
});

test("successful reload clears read errors independently of command failures", async () => {
  let failRead = false;
  let failCmd = true;
  const client = createSendClient(async (command) => {
    if (command === "snapshot") {
      if (failRead) throw { code: "poll_failed" };
      return makeSnapshot({ alias: "Live" });
    }
    if (command === "trustList") return [];
    if (command === "trustDefault") return "ask";
    if (command === "refresh") {
      if (failCmd) throw { code: "refresh_refused" };
      return undefined;
    }
    return undefined;
  });

  const session = createSendSession(client);
  await session.reload();
  assert.equal(session.getState().error, null);

  // Background read fails, then succeeds -> read error clears without needing a command.
  failRead = true;
  await session.reload();
  assert.deepEqual(session.getState().error, { code: "poll_failed" });

  failRead = false;
  await session.reload();
  assert.equal(session.getState().error, null);

  // Command fails -> subsequent successful reload keeps command error visible.
  await assert.rejects(session.run((c) => c.refresh()), { code: "refresh_refused" });
  assert.deepEqual(session.getState().error, { code: "refresh_refused" });

  await session.reload();
  assert.deepEqual(session.getState().error, { code: "refresh_refused" });

  // Successful command clears command error.
  failCmd = false;
  await session.run((c) => c.refresh());
  assert.equal(session.getState().error, null);
});
