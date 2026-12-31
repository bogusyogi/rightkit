import assert from "node:assert/strict";
import test from "node:test";
import {
  BACKGROUND_DEFAULTS,
  type BackgroundBrowser,
  type BackgroundOptions,
  type BrowserSender,
  startBackground,
} from "./background.js";
import { PAGE_MESSAGES } from "./page.js";
import { PENDING_TTL_MS } from "./pending.js";

const ORIGIN = "https://site.example";
const TAB = 7;
const POPUP: BrowserSender = { id: "ext", url: "ext://popup.html" };
const CONTENT: BrowserSender = { id: "ext", tab: { id: TAB }, frameId: 0, url: `${ORIGIN}/login` };

const OPTIONS: BackgroundOptions = {
  hostName: "com.example.host",
  popupPage: "popup.html",
  requestTimeoutMs: 1000,
  pollAlarm: "poll",
  pollMinutes: 0.5,
  maxMatches: 2,
  maxChoices: 1,
  maxItemIdChars: 8,
  badge: { locked: "L", unconfirmed: "U", pending: "P" },
  cardLabels: { holder: "h", number: "n", expiry: "e", "expiry-month": "m", "expiry-year": "y", cvc: "c" },
  addressLabels: {
    fullName: "a",
    givenName: "b",
    familyName: "c",
    organization: "d",
    line1: "e",
    line2: "f",
    city: "g",
    region: "h",
    postalCode: "i",
    country: "j",
    email: "k",
    phone: "l",
  },
};

function gestureOptions(): BackgroundOptions {
  const { badge: _badge, pollAlarm: _pollAlarm, ...options } = OPTIONS;
  return { ...options, gesturePageScript: "content.js" };
}

// One input as the page agent reports it: facts, judged by the core.
function field(key: string, type: string, autocomplete: string) {
  const box = { x: 10, y: 10, width: 100, height: 20 };
  const facts = { type, disabled: false, readOnly: false, ariaHidden: false, display: "block", visibility: "visible", opacity: "1", hit: "self" };
  return { key, formId: "form0", autocomplete, name: key, id: key, box, facts };
}

const VIEWPORT = { width: 800, height: 600 };
const FIELDS = [field("user", "text", "username"), field("pass", "password", "current-password")];
const CARD_FIELDS = [field("num", "text", "cc-number"), field("exp", "text", "cc-exp")];
const ADDRESS_FIELDS = [field("line", "text", "address-line1"), field("zip", "text", "postal-code")];
function reportOf(fields: ReturnType<typeof field>[]) {
  return { viewport: VIEWPORT, forms: { form0: JSON.stringify([`${ORIGIN}/in`]) }, fields, otherControls: [], address: `${ORIGIN}/login` };
}
const CAPTURE = {
  type: PAGE_MESSAGES.captured,
  viewport: VIEWPORT,
  fields: FIELDS,
  values: { user: "sam", pass: "synthetic-pass", other: "dropped" },
};

interface Request {
  method: string;
  params: Record<string, unknown>;
}

// A browser and a native host the test drives. `sessions` is what the host's lockdown answer counts.
function fake(
  options: BackgroundOptions = OPTIONS,
  alarms: number[] = [],
  // A host that pairs: it sees each request as the app does, the signed ones opened.
  paired?: (method: string, params: Record<string, unknown>) => Record<string, unknown> | undefined,
) {
  const requests: Request[] = [];
  const toPage: Array<{ message: Record<string, unknown>; options: unknown }> = [];
  const badges: Array<{ tabId?: number; text: string }> = [];
  const injections: Array<{ target: { tabId: number; documentIds: [string] }; files: [string] }> = [];
  const state = { wrongInjectionDocument: false, sessions: 0, documentId: "doc1", url: `${ORIGIN}/login`, activeTab: TAB, fields: FIELDS, badLockdown: false };
  const events = {
    alarm: (_a: { name: string }): void => {},
    message: (_m: unknown, _s: BrowserSender, _r: (reply: unknown) => void): boolean | undefined => undefined,
    committed: (_d: { tabId: number; frameId: number; url: string }): void => {},
    disconnect: (): void => {},
  };
  let onHost: (message: unknown) => void = () => {};
  const answers: Record<string, () => Record<string, unknown>> = {
    lockdown: () => (state.badLockdown ? {} : { locked: state.sessions > 0, agent_sessions: state.sessions, epoch: 1 }),
    profile_fill: () => ({ number: "4111111111111111", expiry_month: "1", expiry_year: "2030", line1: "1 Road", postal_code: "000" }),
    status: () => ({ exists: true, unlocked: true }),
    matches: () => ({ items: [{ id: "i1", title: "One", username: "sam" }, { id: "i2" }, { id: "i3" }] }),
    profiles: () => ({ items: [{ id: "c1", title: "Card", label: "0000" }, { id: "c2" }] }),
    fill: () => ({ username: "sam", password: "synthetic-pass" }),
    capture: () => ({}),
  };
  const api: BackgroundBrowser = {
    runtime: {
      id: "ext",
      getURL: (path) => `ext://${path}`,
      connectNative: () => ({
        postMessage: (raw) => {
          const sent = raw as { v: number; id: string; method: string; params: Record<string, unknown> };
          const signed = sent.method === "signed";
          const { method, params } = signed
            ? (JSON.parse(sent.params.body as string) as Request)
            : sent;
          requests.push({ method, params });
          const answer = paired?.(method, params) ?? answers[method]?.();
          const code = answer?.refuse;
          queueMicrotask(() => onHost(code ? { v: 1, id: sent.id, ok: false, error: { code } } : { v: 1, id: sent.id, ok: true, result: answer }));
        },
        onMessage: { addListener: (listener) => void (onHost = listener) },
        onDisconnect: { addListener: (listener) => void (events.disconnect = listener) },
      }),
      onMessage: { addListener: (listener) => void (events.message = listener) },
    },
    tabs: {
      get: async () => ({ id: TAB, url: state.url, status: "complete" }),
      query: async () => [{ id: state.activeTab }],
      sendMessage: async (_tabId, raw, options) => {
        const message = raw as Record<string, unknown>;
        toPage.push({ message, options });
        return message.type === PAGE_MESSAGES.describe ? { ok: true, result: reportOf(state.fields) } : { ok: true };
      },
      onRemoved: { addListener: () => {} },
    },
    webNavigation: {
      getFrame: async () => ({ url: state.url, parentFrameId: -1, documentId: state.documentId, documentLifecycle: "active" }),
      onCommitted: { addListener: (listener) => void (events.committed = listener) },
    },
    scripting: {
      executeScript: async (request) => {
        injections.push(request);
        return [{ frameId: 0, documentId: state.wrongInjectionDocument ? "other-doc" : state.documentId }];
      },
    },
    action: { setBadgeText: async (details) => void badges.push(details) },
    alarms: { create: (_name, info) => void alarms.push(info.periodInMinutes), onAlarm: { addListener: (listener) => void (events.alarm = listener) } },
  };
  startBackground(api, options);
  const send = (message: unknown, sender: BrowserSender = POPUP) =>
    new Promise<{ ok: boolean; code?: string; result?: Record<string, unknown> }>((resolve) => {
      events.message(message, sender, (reply) => resolve(reply as { ok: boolean }));
    });
  const asked = (method: string) => requests.filter((request) => request.method === method);
  // The number of the capture the popup would draw now.
  const captureId = async () => ((await send({ type: "popup:state", tabId: TAB })).result?.pending as { captureId?: number } | null)?.captureId;
  return { state, events, toPage, badges, send, asked, injections, captureId };
}

test("background: omitted limits take the defaults, given ones win", () => {
  assert.deepEqual(BACKGROUND_DEFAULTS, {
    requestTimeoutMs: 15000,
    pollMinutes: 0.5,
    maxMatches: 50,
    maxChoices: 50,
    maxItemIdChars: 128,
  });
  const alarms: number[] = [];
  const { pollMinutes: _omitted, ...bare } = OPTIONS;
  fake(bare, alarms);
  fake({ ...OPTIONS, pollMinutes: 2 }, alarms);
  assert.deepEqual(alarms, [BACKGROUND_DEFAULTS.pollMinutes, 2]);
});

test("background: a popup message is refused from any other sender, and nothing reaches the host", async () => {
  const f = fake();
  for (const sender of [CONTENT, { id: "other", url: "ext://popup.html" }, { id: "ext", url: "ext://else.html" }]) {
    assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }, sender), { ok: false, code: "bad_sender" });
  }
  assert.equal(f.asked("fill").length, 0);
  assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }), { ok: true, result: {} });
  assert.equal(f.asked("fill").length, 1);
});

test("background: a login fill writes to exactly the checked document, with no frame id beside it", async () => {
  const f = fake();
  await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" });
  const write = f.toPage.find((sent) => sent.message.type === PAGE_MESSAGES.fill);
  assert.deepEqual(write?.options, { documentId: "doc1" });
  assert.equal(write?.message.passwordKey, "pass");
  assert.equal(write?.message.usernameKey, "user");
  assert.equal(write?.message.password, "synthetic-pass");
  assert.deepEqual(f.asked("fill")[0]?.params, { origin: ORIGIN, top_origin: ORIGIN, frame_id: 0, item_id: "i1" });
});

test("background: an agent session refuses a fill before the host is asked for the secret", async () => {
  const f = fake();
  f.state.sessions = 1;
  assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }), { ok: false, code: "locked" });
  assert.equal(f.asked("fill").length, 0);
});

test("background: an empty or over-long item id is refused before the host is asked", async () => {
  const f = fake();
  for (const itemId of ["", "123456789", 5]) {
    assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId }), { ok: false, code: "bad_item" });
  }
  assert.equal(f.asked("fill").length, 0);
});

test("background: a locked app without a ready device unlock says so, and an older app says nothing", async () => {
  for (const [ready, expected] of [[false, false], [true, undefined], [undefined, undefined]] as const) {
    const f = fake(undefined, undefined, (method) => method === "status" ? { exists: true, unlocked: false, device_unlock_ready: ready } : undefined);
    assert.equal((await f.send({ type: "popup:state", tabId: TAB })).result?.deviceUnlock, expected);
  }
});

test("background: the popup state is bounded by the app's limits and shows nothing under an agent session", async () => {
  const f = fake();
  const open = await f.send({ type: "popup:state", tabId: TAB });
  assert.equal((open.result?.matches as unknown[]).length, 2);
  assert.equal((open.result?.cards as unknown[]).length, 1);
  f.state.sessions = 1;
  const locked = await f.send({ type: "popup:state", tabId: TAB });
  assert.equal(locked.result?.lock, "locked");
  assert.deepEqual(locked.result?.matches, []);
  assert.equal(f.asked("matches").length, 1);
});

test("background: a capture is kept only from the top frame content script, then saved as typed", async () => {
  const f = fake();
  for (const sender of [POPUP, { ...CONTENT, frameId: 1 }, { ...CONTENT, id: "other" }]) {
    assert.deepEqual(await f.send(CAPTURE, sender), { ok: false, code: "bad_sender" });
  }
  assert.deepEqual(await f.send(CAPTURE, CONTENT), { ok: true, result: {} });
  assert.deepEqual(f.badges.at(-1), { tabId: TAB, text: "P" });
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, updateId: "i1", captureId: await f.captureId() }), { ok: true, result: {} });
  const params = f.asked("capture")[0]?.params;
  assert.equal(params?.username, "sam");
  assert.equal(params?.password, "synthetic-pass");
  assert.equal(params?.item_id, "i1");
  assert.equal(params?.origin, ORIGIN);
});

test("background: nothing is captured under an agent session", async () => {
  const f = fake();
  f.state.sessions = 1;
  assert.deepEqual(await f.send(CAPTURE, CONTENT), { ok: false, code: "locked" });
  f.state.sessions = 0;
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB }), { ok: false, code: "nothing_to_save" });
});

test("background: a capture does not follow to another origin, and a lost host drops it", async () => {
  const f = fake();
  await f.send(CAPTURE, CONTENT);
  f.events.committed({ tabId: TAB, frameId: 0, url: "https://other.example/" });
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB }), { ok: false, code: "nothing_to_save" });
  await f.send(CAPTURE, CONTENT);
  f.events.disconnect();
  assert.deepEqual(f.badges.filter((badge) => badge.tabId === undefined).at(-1), { text: "U" });
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB }), { ok: false, code: "nothing_to_save" });
  assert.equal(f.asked("capture").length, 0);
});

test("background: a card or address fill asks for that profile and writes to exactly the checked document", async () => {
  const cases = [
    {
      fields: CARD_FIELDS,
      message: { type: "popup:card", tabId: TAB, itemId: "c1", withCode: false },
      params: { kind: "card", item_id: "c1", cvc: false },
      steps: [
        { fieldKey: "num", value: "4111111111111111" },
        { fieldKey: "exp", value: "01/30" },
      ],
    },
    {
      fields: ADDRESS_FIELDS,
      message: { type: "popup:address", tabId: TAB, itemId: "p1", addressId: "a1" },
      params: { kind: "identity", item_id: "p1", cvc: false, address: "a1" },
      steps: [
        { fieldKey: "line", value: "1 Road" },
        { fieldKey: "zip", value: "000" },
      ],
    },
  ];
  for (const one of cases) {
    const f = fake();
    f.state.fields = one.fields;
    assert.deepEqual(await f.send(one.message), { ok: true, result: {} });
    assert.deepEqual(f.asked("profile_fill")[0]?.params, { origin: ORIGIN, top_origin: ORIGIN, frame_id: 0, ...one.params });
    const write = f.toPage.find((sent) => sent.message.type === PAGE_MESSAGES.write);
    assert.deepEqual(write?.options, { documentId: "doc1" });
    assert.deepEqual(write?.message.steps, one.steps);
  }
});

test("background: a form of the wrong kind is refused before the host is asked for a profile", async () => {
  const f = fake();
  const card = { type: "popup:card", tabId: TAB, itemId: "c1", withCode: false };
  assert.deepEqual(await f.send(card), { ok: false, code: "not_card_form" });
  assert.deepEqual(await f.send({ type: "popup:address", tabId: TAB, itemId: "p1" }), { ok: false, code: "not_address_form" });
  assert.equal(f.asked("profile_fill").length, 0);
});

test("background: a dismissed capture is gone, and only the popup can dismiss it", async () => {
  const f = fake();
  await f.send(CAPTURE, CONTENT);
  assert.deepEqual(await f.send({ type: "popup:dismiss", tabId: TAB }, CONTENT), { ok: false, code: "bad_sender" });
  assert.deepEqual(await f.send({ type: "popup:dismiss", tabId: TAB, captureId: await f.captureId() }), { ok: true, result: {} });
  assert.deepEqual(f.badges.at(-1), { tabId: TAB, text: "" });
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB }), { ok: false, code: "nothing_to_save" });
});

test("background: a capture is not saved once an agent session is active", async () => {
  const f = fake();
  await f.send(CAPTURE, CONTENT);
  f.state.sessions = 1;
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB }), { ok: false, code: "locked" });
  assert.equal(f.asked("capture").length, 0);
});

test("background: the alarm drops an expired capture", async (t) => {
  let clock = 1000;
  t.mock.method(performance, "now", () => clock);
  const f = fake();
  await f.send(CAPTURE, CONTENT);
  clock += PENDING_TTL_MS;
  f.events.alarm({ name: "poll" });
  assert.deepEqual(f.badges.at(-1), { tabId: TAB, text: "" });
  const count = f.badges.length;
  // Nothing is left to dismiss, so no badge is touched again.
  await f.send({ type: "popup:dismiss", tabId: TAB });
  assert.equal(f.badges.length, count);
});

test("background: a new worker announces an unconfirmed first answer to the toolbar and the pages", async () => {
  const f = fake();
  f.state.badLockdown = true;
  await f.send({ type: "popup:state", tabId: TAB });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(f.badges, [{ text: "U" }]);
  assert.deepEqual(f.toPage, [{ message: { type: PAGE_MESSAGES.lock, state: "unconfirmed" }, options: { frameId: 0 } }]);
});

test("gesture mode: only a popup choice injects one packaged script into the document shown by the popup", async () => {
  const alarms: number[] = [];
  const f = fake(gestureOptions(), alarms);
  assert.deepEqual(alarms, []);
  const popup = await f.send({ type: "popup:state", tabId: TAB });
  assert.equal(popup.result?.documentId, "doc1");
  assert.deepEqual(f.injections, []);
  assert.equal(f.toPage.length, 0);
  const fill = { type: "popup:fill", tabId: TAB, itemId: "i1", documentId: "doc1" };
  assert.equal((await f.send(fill, CONTENT)).code, "bad_sender");
  assert.equal((await f.send(CAPTURE, CONTENT)).code, "bad_message");
  assert.equal((await f.send({ type: "popup:save", tabId: TAB }, POPUP)).code, "nothing_to_save");
  assert.equal(f.asked("capture").length, 0);
  const checked = f.asked("lockdown").length;
  assert.equal((await f.send({ type: PAGE_MESSAGES.lockState }, CONTENT)).code, "bad_message");
  assert.equal(f.asked("lockdown").length, checked);
  assert.deepEqual(f.injections, []);
  assert.ok((await f.send(fill)).ok);
  assert.deepEqual(f.injections, [{ target: { tabId: TAB, documentIds: ["doc1"] }, files: ["content.js"] }]);
  assert.equal(f.asked("fill").length, 1);
  assert.deepEqual(f.toPage.find((sent) => sent.message.type === PAGE_MESSAGES.fill)?.options, { documentId: "doc1" });
  f.state.sessions = 1;
  const locked = await f.send({ type: "popup:state", tabId: TAB });
  assert.equal(locked.result?.lock, "locked");
  assert.equal((await f.send(fill)).code, "locked");
  assert.equal(f.asked("fill").length, 1);
  assert.deepEqual(f.badges, []);
});

test("gesture mode: missing grant, different document and nonmatching injection receipt cannot reach host fill", async () => {
  const f = fake(gestureOptions());
  const fill = { type: "popup:fill", tabId: TAB, itemId: "i1" };
  assert.equal((await f.send(fill)).code, "navigated");
  assert.equal((await f.send({ ...fill, documentId: "old-doc" })).code, "navigated");
  assert.deepEqual(f.injections, []);
  f.state.wrongInjectionDocument = true;
  assert.equal((await f.send({ ...fill, documentId: "doc1" })).code, "navigated");
  assert.equal(f.asked("fill").length, 0);
  assert.equal(f.toPage.filter((sent) => sent.message.type === PAGE_MESSAGES.fill).length, 0);
});

test("background: with a pairing key an unapproved browser is shown its code, and a fill spends a click token", async () => {
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({
      key: "public",
      body: JSON.stringify({ method, params }),
      signature: "s",
    }),
  };
  const asked: { method: string; params: Record<string, unknown> }[] = [];
  let paired = false;
  const f = fake({ ...gestureOptions(), signer }, [], (method, params) => {
    asked.push({ method, params });
    if (method === "pair") return { state: paired ? "paired" : "pending", code: "123456" };
    if (method === "gesture") return { token: "once", expires_in: 15 };
    return undefined;
  });
  const before = await f.send({ type: "popup:state", tabId: TAB });
  assert.deepEqual(before.result, { lock: "unpaired", code: "123456" });
  assert.deepEqual(asked.map((one) => one.method), ["pair"]);

  paired = true;
  asked.length = 0;
  assert.equal((await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1", documentId: "doc1" })).ok, true);
  const fills = asked.filter((one) => one.method === "gesture" || one.method === "fill");
  assert.deepEqual(fills.map((one) => one.method), ["gesture", "fill"]);
  assert.equal(fills[1]?.params.token, "once");
});

test("background: a popup vault request is relayed, a secret one after its click, and only those listed", async () => {
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({ key: "public", body: JSON.stringify({ method, params }), signature: "s" }),
  };
  const asked: { method: string; params: Record<string, unknown> }[] = [];
  const f = fake({ ...gestureOptions(), signer }, [], (method, params) => {
    asked.push({ method, params });
    return method === "gesture" ? { token: "once" } : { items: [] };
  });
  await f.send({ type: "popup:vault", method: "popup.search", params: { text: "a" } });
  await f.send({ type: "popup:vault", method: "popup.reveal", params: { id: "i1", field: "password" } });
  assert.deepEqual(asked, [
    { method: "popup.search", params: { text: "a" } },
    { method: "gesture", params: { origin: "popup", item_id: "i1" } },
    { method: "popup.reveal", params: { id: "i1", field: "password", token: "once" } },
  ]);
  for (const [message, sender] of [
    [{ type: "popup:vault", method: "vault.list" }, POPUP],
    [{ type: "popup:vault", method: "popup.search" }, CONTENT],
  ] as const) {
    assert.equal((await f.send(message, sender)).ok, false);
  }
  assert.equal(asked.length, 3);
});

test("background: a sign-in is held only when the app offers to keep it, and kept after a click", async () => {
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({ key: "public", body: JSON.stringify({ method, params }), signature: "s" }),
  };
  let kind = "none";
  const asked: { method: string; params: Record<string, unknown> }[] = [];
  const f = fake({ ...gestureOptions(), signer, offers: { badge: "S" } }, [], (method, params) => {
    asked.push({ method, params });
    if (method === "popup.offer") return { kind, title: "One" };
    if (method === "pair") return { state: "paired" };
    if (method === "gesture") return { token: "once" };
    return method === "popup.keep" ? { kind: "update" } : undefined;
  });
  const pendingNow = async () => (await f.send({ type: "popup:state", tabId: TAB })).result?.pending;
  assert.equal((await f.send(CAPTURE, CONTENT)).ok, true);
  assert.equal(await pendingNow(), null);
  kind = "update";
  await f.send(CAPTURE, CONTENT);
  const { captureId, ...drawn } = (await pendingNow()) as Record<string, unknown>;
  assert.deepEqual(drawn, { username: "sam", updateId: "offer", updateTitle: "One", never: true });
  asked.length = 0;
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, captureId }), { ok: true, result: {} });
  const keep = asked.find((one) => one.method === "popup.keep");
  assert.deepEqual(keep?.params, { origin: ORIGIN, username: "sam", password: "synthetic-pass", token: "once" });
  assert.equal(await pendingNow(), null);
});

// An app that offers to keep every sign-in and refuses `popup.keep` with each code of `refusals` first.
function offering(kind: "new" | "update" = "new", refusals: string[] = []) {
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({ key: "public", body: JSON.stringify({ method, params }), signature: "s" }),
  };
  const candidates = [{ id: "a", title: "One", username: "sam" }];
  const asked: { method: string; params: Record<string, unknown> }[] = [];
  const f = fake({ ...gestureOptions(), signer, offers: { badge: "S" } }, [], (method, params) => {
    asked.push({ method, params });
    if (method === "popup.offer") return kind === "new" ? { kind, title: "", offer: 7, candidates } : { kind, title: "One", offer: 9, id: "a" };
    if (method === "pair") return { state: "paired" };
    if (method === "gesture") return { token: "once" };
    if (method === "popup.never") return {};
    if (method !== "popup.keep") return undefined;
    const code = refusals.shift();
    return code ? { refuse: code } : { kind: "update" };
  });
  const written = () => asked.filter((one) => one.method === "popup.keep" || one.method === "popup.never");
  return { f, candidates, written };
}

test("background: an offer with candidates saves the one picked, or a new login, and no login the offer did not name", async () => {
  const { f, candidates, written } = offering();
  await f.send(CAPTURE, CONTENT);
  const pending = (await f.send({ type: "popup:state", tabId: TAB })).result?.pending as Record<string, unknown>;
  assert.deepEqual(pending.choices, candidates);
  const captureId = await f.captureId();
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, choiceId: "b", captureId }), { ok: false, code: "not_offered" });
  assert.equal(written().length, 0);
  // The held password is still there to try again.
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, choiceId: "a", captureId }), { ok: true, result: {} });
  assert.deepEqual(written()[0]?.params, { origin: ORIGIN, username: "sam", password: "synthetic-pass", token: "once", id: "a", offer: 7 });
  await f.send(CAPTURE, CONTENT);
  await f.send({ type: "popup:save", tabId: TAB, captureId: await f.captureId() });
  assert.deepEqual(written()[1]?.params, { origin: ORIGIN, username: "sam", password: "synthetic-pass", token: "once", new: true });
});

test("background: a capture replaced before the click is neither written, dismissed nor silenced", async () => {
  for (const answer of [{ type: "popup:save", choiceId: "a" }, { type: "popup:save" }, { type: "popup:dismiss" }, { type: "popup:never" }]) {
    const { f, written } = offering();
    await f.send(CAPTURE, CONTENT);
    const drawn = await f.captureId();
    await f.send(CAPTURE, CONTENT);
    const held = await f.captureId();
    assert.notEqual(held, drawn);
    for (const captureId of [drawn, undefined]) {
      assert.deepEqual(await f.send({ ...answer, tabId: TAB, captureId }), { ok: false, code: "offer_replaced" }, JSON.stringify(answer));
    }
    assert.equal(written().length, 0);
    assert.equal(await f.captureId(), held);
    assert.deepEqual(await f.send({ ...answer, tabId: TAB, captureId: held }), { ok: true, result: {} });
  }
});

test("background: a refusal the person can retry keeps the capture, another drops it", async () => {
  for (const code of ["not_offered", "conflict", "offer_replaced", "timeout", "host_unavailable", "engine_unavailable"]) {
    const { f } = offering("update", [code]);
    await f.send(CAPTURE, CONTENT);
    const captureId = await f.captureId();
    assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, captureId }), { ok: false, code });
    assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, captureId }), { ok: true, result: {} }, code);
  }
  const { f } = offering("update", ["locked"]);
  await f.send(CAPTURE, CONTENT);
  const captureId = await f.captureId();
  await f.send({ type: "popup:save", tabId: TAB, captureId });
  assert.deepEqual(await f.send({ type: "popup:save", tabId: TAB, captureId }), { ok: false, code: "nothing_to_save" });
});

test("background: a sign-in the person did not touch the page for leaves the unanswered one", async () => {
  const { f } = offering();
  const untouched = { ...CAPTURE, activated: false };
  // With nothing held it is offered like any other.
  await f.send(untouched, CONTENT);
  const first = await f.captureId();
  assert.notEqual(first, undefined);
  await f.send(untouched, CONTENT);
  assert.equal(await f.captureId(), first);
  await f.send(CAPTURE, CONTENT);
  assert.notEqual(await f.captureId(), first);
});

test("background: on a page that asks only for a one-time code, the fill writes the code into that field", async () => {
  const f = fake(OPTIONS, [], (method) => (method === "totp" ? { code: "123456" } : undefined));
  f.state.fields = [field("otp", "text", "one-time-code")];
  assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }), { ok: true, result: {} });
  const write = f.toPage.find((sent) => sent.message.type === PAGE_MESSAGES.write);
  assert.deepEqual(write?.message.steps, [{ fieldKey: "otp", value: "123456" }]);
  assert.equal(f.asked("fill").length, 0);
});

test("background: on a page that asks only for the user name, the fill writes the name and sends the page no password", async () => {
  const f = fake();
  f.state.fields = [field("user", "text", "username")];
  assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }), { ok: true, result: {} });
  const write = f.toPage.find((sent) => sent.message.type === PAGE_MESSAGES.write);
  assert.deepEqual(write?.message.steps, [{ fieldKey: "user", value: "sam" }]);
  assert.equal(JSON.stringify(f.toPage).includes("synthetic-pass"), false);
  assert.equal(f.asked("fill").length, 0, "the password was never fetched");
});

test("background: a hidden password field that shows itself before the write stops the fill", async () => {
  const hidden = field("pass", "password", "current-password");
  hidden.facts.display = "none";
  const f = fake(OPTIONS, [], (method) => {
    if (method === "matches") f.state.fields = [field("user", "text", "username"), field("pass", "password", "current-password")];
    return undefined;
  });
  f.state.fields = [field("user", "text", "username"), hidden];
  assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }), { ok: false, code: "binding_changed" });
  assert.equal(f.toPage.some((sent) => sent.message.type === PAGE_MESSAGES.write || sent.message.type === PAGE_MESSAGES.fill), false);
});

test("background: a user name step that changes while the host answers is not written", async () => {
  const f = fake(OPTIONS, [], (method) => {
    if (method === "matches") f.state.fields = [field("other", "text", "username")];
    return undefined;
  });
  f.state.fields = [field("user", "text", "username")];
  assert.deepEqual(await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1" }), { ok: false, code: "binding_changed" });
  assert.equal(f.toPage.some((sent) => sent.message.type === PAGE_MESSAGES.write), false);
});

test("background: a held sign-in goes when an agent appears or its time is up, and no page is left locked", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({ key: "public", body: JSON.stringify({ method, params }), signature: "s" }),
  };
  const f = fake({ ...gestureOptions(), signer, offers: { badge: "S" } }, [], (method) => {
    if (method === "popup.offer") return { kind: "new", title: "" };
    return method === "pair" ? { state: "paired" } : undefined;
  });
  const pendingNow = async () => (await f.send({ type: "popup:state", tabId: TAB })).result?.pending;
  await f.send(CAPTURE, CONTENT);
  assert.notEqual(await pendingNow(), null);
  f.state.sessions = 1;
  await f.send({ type: "popup:state", tabId: TAB });
  assert.deepEqual((await f.send({ type: PAGE_MESSAGES.lockState }, CONTENT)).result, { state: "open" });
  f.state.sessions = 0;
  assert.equal(await pendingNow(), null, "the agent session dropped it");

  await f.send(CAPTURE, CONTENT);
  f.badges.length = 0;
  t.mock.method(performance, "now", () => Number.MAX_SAFE_INTEGER);
  t.mock.timers.tick(PENDING_TTL_MS);
  assert.deepEqual(f.badges.at(-1), { tabId: TAB, text: "" });
});

test("background: a page fill's click token and fill name the document the browser reported, a popup token none", async () => {
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({ key: "public", body: JSON.stringify({ method, params }), signature: "s" }),
  };
  const asked: { method: string; params: Record<string, unknown> }[] = [];
  const f = fake({ ...gestureOptions(), signer }, [], (method, params) => {
    asked.push({ method, params });
    return method === "gesture" ? { token: "once" } : undefined;
  });
  assert.equal((await f.send({ type: "popup:fill", tabId: TAB, itemId: "i1", documentId: "doc1" })).ok, true);
  const sent = (method: string) => asked.find((one) => one.method === method)?.params;
  assert.deepEqual(sent("gesture"), { origin: ORIGIN, item_id: "i1", document_id: "doc1", frame_id: 0 });
  assert.deepEqual(sent("fill"), { origin: ORIGIN, top_origin: ORIGIN, frame_id: 0, item_id: "i1", document_id: "doc1", token: "once" });
});

test("background: a new login and a copy are relayed after their click, a new one bound to \"new\"", async () => {
  const signer = {
    publicKey: async () => "public",
    sign: async (method: string, params: Record<string, unknown>) => ({ key: "public", body: JSON.stringify({ method, params }), signature: "s" }),
  };
  const asked: { method: string; params: Record<string, unknown> }[] = [];
  const f = fake({ ...gestureOptions(), signer }, [], (method, params) => {
    asked.push({ method, params });
    return method === "gesture" ? { token: "once" } : {};
  });
  await f.send({ type: "popup:vault", method: "popup.create", params: { title: "T", username: "sam" } });
  await f.send({ type: "popup:vault", method: "popup.copy", params: { id: "i1", field: "password" } });
  await f.send({ type: "popup:vault", method: "popup.recent", params: {} });
  assert.deepEqual(asked, [
    { method: "gesture", params: { origin: "popup", item_id: "new" } },
    { method: "popup.create", params: { title: "T", username: "sam", token: "once" } },
    { method: "gesture", params: { origin: "popup", item_id: "i1" } },
    { method: "popup.copy", params: { id: "i1", field: "password", token: "once" } },
    { method: "popup.recent", params: {} },
  ]);
});

test("background: a plain update names the login that was shown", async () => {
  const { f, written } = offering("update");
  await f.send(CAPTURE, CONTENT);
  await f.send({ type: "popup:save", tabId: TAB, captureId: await f.captureId() });
  assert.deepEqual(written()[0]?.params, { origin: ORIGIN, username: "sam", password: "synthetic-pass", token: "once", id: "a", offer: 9 });
});
