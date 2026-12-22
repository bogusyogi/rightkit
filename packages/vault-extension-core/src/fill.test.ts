import assert from "node:assert/strict";
import test from "node:test";
import type { FillTarget } from "./frames.js";
import { type FillPorts, type FillSpec, fillTransaction, untilApproved } from "./fill.js";
import type { LockState } from "./lockdown.js";
import type { PageReport } from "./login.js";
import { Refusal } from "./refusal.js";

const ORIGIN = "https://shop.example.com";
const NOW = 1000;
const PAGE: PageReport = { viewport: { width: 1280, height: 800 }, forms: [], documentOrder: [] };

function target(documentId: string): FillTarget {
  return { tabId: 4, frameId: 0, documentId, origin: ORIGIN, topOrigin: ORIGIN, topDocumentId: documentId };
}

function openAt(at: number, epoch: number): LockState {
  return { kind: "open", at, epoch };
}

// Ports that record every call in `log`, answer from the given queues, and default to an open engine and the same place.
function fakePorts(log: string[], queues: { targets?: FillTarget[]; locks?: LockState[] } = {}): FillPorts {
  const targets = [...(queues.targets ?? [])];
  const locks = [...(queues.locks ?? [])];
  return {
    now: () => NOW,
    confirm: async () => {
      log.push("confirm");
      return locks.shift() ?? openAt(NOW, 1);
    },
    activeTab: async () => {
      log.push("activeTab");
    },
    target: async () => {
      log.push("target");
      const next = targets.shift();
      if (next === undefined) throw new Refusal("no_frame");
      return next;
    },
    describePage: async (_tabId, documentId) => {
      log.push(`describe:${documentId}`);
      return PAGE;
    },
  };
}

function spec(log: string[], over: Partial<FillSpec<string, string>> = {}): FillSpec<string, string> {
  return {
    precheck: () => {
      log.push("precheck");
    },
    ask: async () => {
      log.push("ask");
      return "answer";
    },
    check: () => {
      log.push("check");
    },
    plan: () => {
      log.push("plan");
      return "step";
    },
    deliver: async () => {
      log.push("deliver");
    },
    ...over,
  };
}

function refusedWith(code: string): (error: unknown) => boolean {
  return (error: unknown) => error instanceof Refusal && error.code === code;
}

test("transaction: the order is lockdown, tab, place, description, precheck, ask, lockdown again, tab, place, check, description, place again, plan, deliver", async () => {
  const log: string[] = [];
  await fillTransaction(fakePorts(log, { targets: [target("DOC-1"), target("DOC-1"), target("DOC-1")] }), 4, "fill", spec(log));
  assert.deepEqual(log, [
    "confirm",
    "activeTab",
    "target",
    "describe:DOC-1",
    "precheck",
    "ask",
    "confirm",
    "activeTab",
    "target",
    "check",
    "describe:DOC-1",
    "target",
    "plan",
    "deliver",
  ]);
});

test("transaction: a page that moved while the host answered refuses before the answer is checked, described or planned", async () => {
  const log: string[] = [];
  await assert.rejects(
    fillTransaction(fakePorts(log, { targets: [target("DOC-1"), target("DOC-2")] }), 4, "fill", spec(log)),
    refusedWith("navigated"),
  );
  assert.equal(log.includes("ask"), true);
  assert.equal(log.includes("check"), false);
  assert.equal(log.filter((entry) => entry.startsWith("describe:")).length, 1);
  assert.equal(log.includes("plan"), false);
  assert.equal(log.includes("deliver"), false);
});

test("transaction: the place is read once more after the final description, and a move there refuses with no delivery", async () => {
  const log: string[] = [];
  await assert.rejects(
    fillTransaction(fakePorts(log, { targets: [target("DOC-1"), target("DOC-1"), target("DOC-2")] }), 4, "fill", spec(log)),
    refusedWith("navigated"),
  );
  assert.equal(log.includes("plan"), false);
  assert.equal(log.includes("deliver"), false);
});

test("transaction: a lockdown that is not the same epoch on the second check refuses as locked, with no delivery", async () => {
  const log: string[] = [];
  const locks = [openAt(NOW, 1), openAt(NOW, 2)];
  await assert.rejects(
    fillTransaction(fakePorts(log, { locks, targets: [target("DOC-1"), target("DOC-1")] }), 4, "reveal", spec(log)),
    refusedWith("locked"),
  );
  assert.equal(log.includes("deliver"), false);
});

test("transaction: an agent session that starts while the host answers refuses as locked", async () => {
  const log: string[] = [];
  const locks: LockState[] = [openAt(NOW, 1), { kind: "locked", at: NOW, sessions: 1, epoch: 1 }];
  await assert.rejects(
    fillTransaction(fakePorts(log, { locks, targets: [target("DOC-1"), target("DOC-1")] }), 4, "fill", spec(log)),
    refusedWith("locked"),
  );
  assert.equal(log.includes("deliver"), false);
});

test("transaction: a refused precheck stops before the host is asked", async () => {
  const log: string[] = [];
  const refusing = spec(log, {
    precheck: () => {
      throw new Refusal("no_login_form");
    },
  });
  await assert.rejects(fillTransaction(fakePorts(log, { targets: [target("DOC-1")] }), 4, "fill", refusing), refusedWith("no_login_form"));
  assert.equal(log.includes("ask"), false);
});

test("transaction: an answer the check refuses is not written, and the page is not described again", async () => {
  const log: string[] = [];
  const refusing = spec(log, {
    check: () => {
      throw new Refusal("no_secret");
    },
  });
  await assert.rejects(
    fillTransaction(fakePorts(log, { targets: [target("DOC-1"), target("DOC-1")] }), 4, "fill", refusing),
    refusedWith("no_secret"),
  );
  assert.equal(log.filter((entry) => entry.startsWith("describe")).length, 1);
  assert.equal(log.includes("deliver"), false);
});

test("transaction: a plan that refuses delivers nothing", async () => {
  const log: string[] = [];
  const refusing = spec(log, {
    plan: () => {
      throw new Refusal("binding_changed");
    },
  });
  await assert.rejects(
    fillTransaction(fakePorts(log, { targets: [target("DOC-1"), target("DOC-1"), target("DOC-1")] }), 4, "reveal", refusing),
    refusedWith("binding_changed"),
  );
  assert.equal(log.includes("deliver"), false);
});

test("transaction: the plan is made for the place read last, and that place is what is delivered to", async () => {
  // Three equal places that are three different objects, so only identity tells which one reached the plan and the write.
  const [first, second, third] = [target("DOC-1"), target("DOC-1"), target("DOC-1")];
  const seen: FillTarget[] = [];
  const log: string[] = [];
  await fillTransaction(
    fakePorts(log, { targets: [first, second, third] }),
    4,
    "fill",
    spec(log, {
      plan: (_pages, where) => {
        seen.push(where);
        return "step";
      },
      deliver: async (where) => {
        seen.push(where);
      },
    }),
  );
  assert.equal(seen.length, 2);
  assert.equal(seen[0], third);
  assert.equal(seen[1], third);
});

test("approval: a pending answer is asked again, and a place that moves while waiting stops the wait", async () => {
  const log: string[] = [];
  let asks = 0;
  const value = await untilApproved(
    fakePorts(log, { targets: [target("DOC-1")] }),
    "reveal",
    4,
    target("DOC-1"),
    async () => {
      asks += 1;
      if (asks === 1) throw new Refusal("approval_pending");
      return "done";
    },
    1000,
    1,
  );
  assert.equal(value, "done");
  assert.equal(asks, 2);

  await assert.rejects(
    untilApproved(
      fakePorts(log, { targets: [target("DOC-2")] }),
      "reveal",
      4,
      target("DOC-1"),
      async () => {
        throw new Refusal("approval_pending");
      },
      1000,
      1,
    ),
    refusedWith("navigated"),
  );
});

test("approval: a wait that runs out refuses, and any other refusal passes through unchanged", async () => {
  const log: string[] = [];
  await assert.rejects(
    untilApproved(
      fakePorts(log),
      "reveal",
      4,
      target("DOC-1"),
      async () => {
        throw new Refusal("approval_pending");
      },
      0,
      1,
    ),
    refusedWith("approval_timeout"),
  );
  await assert.rejects(
    untilApproved(
      fakePorts(log),
      "reveal",
      4,
      target("DOC-1"),
      async () => {
        throw new Refusal("denied");
      },
      1000,
      1,
    ),
    refusedWith("denied"),
  );
});
