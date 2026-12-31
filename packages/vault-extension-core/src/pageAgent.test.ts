import assert from "node:assert/strict";
import test from "node:test";
import { PAGE_MESSAGES, startPageAgent } from "./page.js";
import { judgeCapture, judgeWriteRefusal, pageExpectations } from "./pageJudge.js";

// The latest description the agent gave, from which the core builds what the agent must still see at a write.
let described: unknown;

// Just enough of a page for the agent: one form with a user name and a password field.
class FakeForm {
  isConnected = true;
  actionValue = "https://site.example/in";
  inputs: FakeInput[] = [];
  get action(): string {
    return this.actionValue;
  }
  querySelectorAll(): FakeInput[] {
    return this.inputs.filter((input) => input.type === "password");
  }
}

class FakeInput {
  disabled = false;
  readOnly = false;
  name = "";
  id = "";
  #value = "";
  readonly type: string;
  readonly form: FakeForm;
  constructor(type: string, form: FakeForm) {
    this.type = type;
    this.form = form;
  }
  get value(): string {
    return this.#value;
  }
  set value(next: string) {
    this.#value = next;
  }
  getAttribute(): null {
    return null;
  }
  getBoundingClientRect() {
    return { left: 10, top: this.type === "password" ? 50 : 10, width: 100, height: 20 };
  }
  contains(): boolean {
    return false;
  }
  dispatchEvent(): boolean {
    return true;
  }
}

type Reply = { ok: boolean; snapshot?: unknown; result?: { documentOrder: string[] } };

function page(protocol = "https:", framed = false) {
  const form = new FakeForm();
  const user = new FakeInput("text", form);
  const password = new FakeInput("password", form);
  form.inputs = [user, password];
  const sent: Array<Record<string, unknown>> = [];
  const banners: boolean[] = [];
  let listener: ((m: unknown, s: { id?: string; tab?: unknown }, r: (reply: unknown) => void) => unknown) | null = null;
  const heard: Record<string, (event: unknown) => void> = {};
  const window = { innerWidth: 800, innerHeight: 600, top: null as unknown };
  window.top = framed ? {} : window;
  Object.assign(globalThis, {
    window,
    location: { protocol, origin: "https://site.example" },
    HTMLInputElement: FakeInput,
    HTMLFormElement: FakeForm,
    getComputedStyle: () => ({ display: "block", visibility: "visible", opacity: "1" }),
    document: {
      visibilityState: "visible",
      forms: [form],
      querySelectorAll: (selector: string) => (selector === "input" ? form.inputs : []),
      elementFromPoint: (_x: number, y: number) => (y > 40 ? password : user),
      addEventListener: (name: string, handler: (event: unknown) => void) => void (heard[name] = handler),
    },
  });
  startPageAgent({
    runtime: {
      id: "ext",
      sendMessage: async (message) => {
        sent.push(message as Record<string, unknown>);
        return { ok: true, result: { state: "open" } };
      },
      onMessage: { addListener: (next) => void (listener = next) },
    },
    showBanner: (show) => void banners.push(show),
  });
  const send = (message: unknown, id = "ext", tab?: unknown): Reply | undefined => {
    let reply: Reply | undefined;
    listener?.(message, { id, tab }, (value) => void (reply = value as Reply));
    if ((message as { type?: unknown }).type === PAGE_MESSAGES.describe && reply?.result) described = reply.result;
    return reply;
  };
  const refused = (message: unknown): string | null => {
    const reply = send(message);
    assert.equal(reply?.ok, false);
    return judgeWriteRefusal(reply, message);
  };
  return { window, form, user, password, sent, banners, send, refused, listening: () => listener !== null, submit: (e: unknown) => heard["submit"]?.(e), act: (name: string, e: unknown) => heard[name]?.(e) };
}

function writeOf(keys: string[], origin = "https://site.example") {
  return {
    type: PAGE_MESSAGES.write,
    origin,
    formId: "form0",
    steps: keys.map((fieldKey) => ({ fieldKey, value: "synthetic" })),
    expect: pageExpectations(described, "form0", keys, origin),
  };
}

function fillOf(keys: string[], origin = "https://site.example") {
  return {
    type: PAGE_MESSAGES.fill,
    origin,
    formId: "form0",
    usernameKey: keys[0],
    passwordKey: keys[1],
    username: "sam",
    password: "synthetic-pass",
    expect: pageExpectations(described, "form0", keys, origin),
  };
}

test("page agent: a frame that is not the top one is left alone, and a fill there is refused", () => {
  assert.equal(page("https:", true).listening(), false);
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  p.window.top = {};
  assert.equal(p.refused(fillOf(keys)), "not_top_frame");
  assert.equal(p.password.value, "");
});

test("page agent: the description names the forms that hold a text area or a list, and the page's address", () => {
  const p = page();
  const scope = globalThis as unknown as { document: { forms: FakeForm[]; querySelectorAll: (selector: string) => unknown[] }; location: object };
  const control = (form: FakeForm | null) => ({ form, tabIndex: -1, getAttribute: () => "true", getBoundingClientRect: () => ({ width: 0, height: 0 }) });
  scope.document.querySelectorAll = (selector) => (selector === "input" ? p.form.inputs : selector === "textarea, select" ? [control(scope.document.forms[0] ?? null), control(null)] : []);
  Object.assign(scope.location, { href: "https://site.example/login" });
  const result = p.send({ type: PAGE_MESSAGES.describe })?.result as unknown as { otherControls: Array<{ formId: string; tabIndex: number; box: object; facts: object }>; address: string };
  assert.deepEqual(result.otherControls.map((entry) => entry.formId), ["form0", "document"]);
  assert.deepEqual(result.otherControls[0]?.box, { width: 0, height: 0 });
  assert.deepEqual(result.otherControls[0]?.facts, { display: "block", visibility: "visible", opacity: "1", ariaHidden: true });
  assert.equal(result.otherControls[0]?.tabIndex, -1);
  assert.equal(result.address, "https://site.example/login");
});

test("page agent: a message from a sender that has a tab is ignored", () => {
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  assert.equal(p.send(fillOf(keys), "ext", { id: 1 }), undefined);
  assert.equal(p.password.value, "");
});

test("page agent: a login fill is refused for another origin, a stale key, a read-only field and a changed form", () => {
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  assert.equal(p.refused(fillOf(keys, "https://other.example")), "navigated");
  assert.equal(p.refused({ ...fillOf(keys), passwordKey: "gone" }), "stale_field");
  p.password.readOnly = true;
  assert.equal(p.refused(fillOf(keys)), "field_not_usable");
  p.password.readOnly = false;
  p.form.actionValue = "https://other.example/in";
  assert.equal(p.refused(fillOf(keys)), "form_changed");
  assert.equal(p.user.value, "");
  assert.equal(p.password.value, "");
  p.form.actionValue = "https://site.example/in";
  // A mutated username field causes the page agent to write nothing and return snapshot (Rust decides fallback).
  p.user.readOnly = true;
  const partialRefusal = p.send(fillOf(keys));
  assert.equal(partialRefusal?.ok, false);
  assert.equal(p.user.value, "");
  assert.equal(p.password.value, "");
  p.user.readOnly = false;
  assert.equal(p.send(fillOf(keys))?.ok, true);
  assert.equal(p.user.value, "sam");
  assert.equal(p.password.value, "synthetic-pass");
});

test("page agent: a locked state refuses a login fill", () => {
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  p.send({ type: PAGE_MESSAGES.lock, state: "locked" });
  assert.equal(p.refused(fillOf(keys)), "locked");
  assert.equal(p.password.value, "");
});

test("page agent: a page that is not https is left alone", () => {
  assert.equal(page("http:").listening(), false);
  assert.equal(page().listening(), true);
});

test("page agent: a message from another extension is ignored", () => {
  const p = page();
  assert.equal(p.send({ type: PAGE_MESSAGES.describe }, "other"), undefined);
  assert.equal(p.send({ type: PAGE_MESSAGES.describe })?.ok, true);
});

test("page agent: a write is all or nothing, and stale handles, another origin and a changed form are refused", () => {
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  assert.equal(p.refused(writeOf([keys[0] ?? "", "gone"])), "stale_field");
  assert.equal(p.user.value, "");
  assert.equal(p.refused(writeOf(keys, "https://other.example")), "navigated");
  p.password.readOnly = true;
  assert.equal(p.refused(writeOf(keys)), "field_not_usable");
  assert.equal(p.user.value, "");
  p.password.readOnly = false;
  p.form.actionValue = "https://other.example/in";
  assert.equal(p.refused(writeOf(keys)), "form_changed");
  p.form.actionValue = "https://site.example/in";
  assert.equal(p.send(writeOf(keys))?.ok, true);
  assert.equal(p.password.value, "synthetic");
});

test("page agent: a locked state shows the notice and refuses describing and writing", () => {
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  p.send({ type: PAGE_MESSAGES.lock, state: "locked" });
  assert.equal(p.banners.at(-1), true);
  assert.equal(p.refused({ type: PAGE_MESSAGES.describe }), "locked");
  assert.equal(p.refused(writeOf(keys)), "locked");
});

test("page agent: only a trusted submit in the open state is reported", async () => {
  const p = page();
  p.user.value = "sam";
  p.password.value = "synthetic-pass";
  const captured = () => p.sent.filter((message) => message.type === PAGE_MESSAGES.captured);
  await Promise.resolve();
  p.submit({ isTrusted: false, target: p.form });
  assert.equal(captured().length, 0);
  p.submit({ isTrusted: true, target: p.form });
  assert.equal(judgeCapture(captured()[0])?.password, "synthetic-pass");
  p.send({ type: PAGE_MESSAGES.lock, state: "unconfirmed" });
  p.submit({ isTrusted: true, target: p.form });
  assert.equal(captured().length, 1);
});

test("page agent: a user name write is refused once a password field the core did not judge is there", () => {
  const p = page();
  const keys = p.send({ type: PAGE_MESSAGES.describe })?.result?.documentOrder ?? [];
  const message = writeOf([keys[0] ?? ""]);
  const passwords = writeOf(keys).expect as { stamps: Record<string, string> };
  const judged = { [keys[1] ?? ""]: passwords.stamps[keys[1] ?? ""] };
  const expect = message.expect as Record<string, unknown>;
  const unjudged = p.send({ ...message, expect: { ...expect, passwords: {} } }) as { ok: boolean; reason?: string };
  assert.deepEqual([unjudged.ok, unjudged.reason, p.user.value], [false, "binding_changed", ""]);
  assert.equal(p.send({ ...message, expect: { ...expect, passwords: judged } })?.ok, true);
});

test("page agent: a submit says whether the person had just acted and typed in the form", async () => {
  const p = page();
  p.password.value = "synthetic-pass";
  await Promise.resolve();
  const reported = () => {
    p.submit({ isTrusted: true, target: p.form });
    const last = p.sent.filter((message) => message.type === PAGE_MESSAGES.captured).at(-1);
    return [last?.activated, last?.typed];
  };
  p.act("keydown", { isTrusted: false, target: p.password });
  assert.deepEqual(reported(), [false, false]);
  p.act("keydown", { isTrusted: true, target: p.password });
  assert.deepEqual(reported(), [true, true]);
  // Typed since the last capture, not ever.
  assert.deepEqual(reported(), [true, false]);
});
