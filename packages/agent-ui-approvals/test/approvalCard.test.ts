// What keeps an agent's request from being approved by accident: Deny has the focus first, Escape
// denies, and Enter does nothing unless a button has the focus.
import test from "node:test";
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";

const dom = new JSDOM("<!doctype html><div id=root></div>");
const calls: string[] = [];
let denied: unknown;
const card = {
  id: "one", kind: "send", thread: null, agent_name: "bot", account: "a@example.com", expires_at: 0,
  reply_to: "", to: ["b@example.com"], cc: [], bcc: [], subject: "Hello", body: "Text", html_only: false,
  html_differs: false, html_text: "", attachments: [], attach: null, edited_since_created: false, content_hash: "h",
};
Object.assign(dom.window, {
  // The native side of the app.
  __TAURI_INTERNALS__: {
    invoke: async (command: string, args?: { id?: string }) => {
      calls.push(command);
      if (command === "agent_approval_deny") denied = args?.id;
      if (command === "agent_approval_card") return card;
      return { status: command === "agent_approval_deny" ? "denied" : "sent" };
    },
  },
});
Object.assign(globalThis, {
  window: dom.window,
  document: dom.window.document,
  HTMLElement: dom.window.HTMLElement,
  HTMLButtonElement: dom.window.HTMLButtonElement,
  IS_REACT_ACT_ENVIRONMENT: true,
});

test("Deny has the focus first, Enter outside a button does nothing, and Escape denies", async () => {
  const { act, createElement: h } = await import("react");
  const { createRoot } = await import("react-dom/client");
  const { useApprovalCardModel } = await import("../src/approvals/hooks/useApprovalCardModel");
  const now = Date.now();
  const approvals = {
    queue: [{ id: "one", kind: "send" as const, agent_name: "bot", account: "a@example.com", created_at: now, expires_at: now + 60_000 }],
    now,
    refresh: async () => {},
    dispatch: () => {},
  };
  let escape = () => {};
  function Card() {
    const model = useApprovalCardModel("one", { approvals });
    const request = model.request;
    escape = model.onEscape;
    return h("div", { id: "card", tabIndex: -1, onKeyDown: model.onKeyDown },
      h("button", { id: "deny", ref: model.denyRef, disabled: !request?.canDeny, onClick: request?.deny }),
      h("button", { id: "approve", disabled: !request?.canApprove, onClick: request?.approve }));
  }
  const root = createRoot(dom.window.document.getElementById("root")!);
  await act(async () => root.render(h(Card)));

  const find = (id: string) => dom.window.document.getElementById(id) as HTMLButtonElement;
  assert.equal(find("approve").disabled, false, "the request can be approved, so the rest is not empty proof");
  assert.equal(dom.window.document.activeElement?.id, "deny");

  const enter = (id: string) => {
    const event = new dom.window.KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true });
    act(() => { find(id).dispatchEvent(event); });
    return event.defaultPrevented;
  };
  assert.equal(enter("card"), true);
  assert.equal(enter("deny"), false);
  assert.ok(!calls.includes("agent_approval_approve"));

  await act(async () => escape());
  assert.equal(denied, "one");
  assert.ok(!calls.includes("agent_approval_approve"));
  await act(async () => root.unmount());
});
