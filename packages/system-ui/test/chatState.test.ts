// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useChatState, type ChatClient, type ChatPeer, type ChatReceipt } from "../src/chatState.js";

// Node's own `localStorage` hides the page's.
vi.stubGlobal("localStorage", (globalThis as unknown as { jsdom: { window: Window } }).jsdom.window.localStorage);

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const peer = (id: string): ChatPeer => ({
  id, name: `chat ${id}`, display: `chat ${id}`, device: "here", local: true, kind: "claude", state: "idle",
  liveness: "live", updatedMs: null, folder: "", account: "",
});

/** Two chats, and sends that stay open until the test settles them. */
async function openChats() {
  const open = new Map<string, { took: (state: string) => void; failed: (why: string) => void }>();
  const client: ChatClient = {
    status: () => Promise.resolve({ enabled: true, hubRunning: true, device: "here", chatsHere: 2, links: [] }),
    inbox: () => Promise.resolve({ messages: [], evicted: 0 }),
    peers: () => Promise.resolve([peer("a"), peer("b")]),
    send: (target) => new Promise<ChatReceipt>((resolve, reject) => {
      open.set(target, {
        took: (state) => resolve({ msgId: `m-${target}`, chat: target, state, detail: `detail ${target}` }),
        failed: (why) => reject(new Error(why)),
      });
    }),
    link: () => Promise.reject(new Error("not in this test")),
    unlink: () => Promise.reject(new Error("not in this test")),
  };
  const { result } = renderHook(() => useChatState({ client, keptChatKey: "chat", keptDraftKey: "draft" }));
  await waitFor(() => expect(result.current.list).toHaveLength(2));
  return {
    now: () => result.current,
    choose: (id: string) => act(() => result.current.setSelectedId(id)),
    write: (text: string) => act(() => result.current.setDraft(text)),
    send: () => act(() => result.current.send()),
    settle: async (id: string, how: "took" | "failed", what: string) => {
      const pending = open.get(id);
      if (!pending) throw new Error(`nothing was sent to ${id}`);
      await act(async () => pending[how](what));
    },
  };
}

it("the outcome of a send is shown with the chat it went to, and each chat has its own draft", async () => {
  const chats = await openChats();
  chats.choose("a");
  chats.write("yes");
  chats.send();
  chats.choose("b");
  expect(chats.now().draft).toBe("");
  chats.write("yes");
  await chats.settle("a", "took", "delivered");
  expect(chats.now().receipt).toBeNull();
  expect(chats.now().draft).toBe("yes");
  chats.choose("a");
  expect(chats.now().receipt?.detail).toBe("detail a");
  expect(chats.now().draft).toBe("");
});

it("a slow send to one chat does not hold up another, and its late error is kept for its own chat", async () => {
  const chats = await openChats();
  chats.choose("a");
  chats.write("first");
  chats.send();
  expect(chats.now().canSend).toBe(false);
  chats.choose("b");
  chats.write("second");
  expect(chats.now().canSend).toBe(true);
  chats.send();
  await chats.settle("b", "took", "delivered");
  expect(chats.now().draft).toBe("");
  await chats.settle("a", "failed", "ssh is gone");
  expect(chats.now().sendError).toBeNull();
  chats.choose("a");
  expect(chats.now().sendError).toContain("ssh is gone");
});

it("a late receipt clears only what was sent, not the same words typed again", async () => {
  const chats = await openChats();
  chats.choose("a");
  chats.write("yes");
  chats.send();
  chats.write("");
  chats.write("yes");
  await chats.settle("a", "took", "delivered");
  expect(chats.now().draft).toBe("yes");
});

it("a draft kept before each chat had its own goes to the chat that was selected", async () => {
  localStorage.setItem("chat", "a");
  localStorage.setItem("draft", "half written");
  const chats = await openChats();
  expect(chats.now().draft).toBe("half written");
  expect(localStorage.getItem("draft")).toBeNull();
  chats.choose("b");
  expect(chats.now().draft).toBe("");
  chats.choose("a");
  expect(chats.now().draft).toBe("half written");
});

it("a message taken after the screen was left is not offered again as a draft", async () => {
  let take: (receipt: ChatReceipt) => void = () => {};
  const client: ChatClient = {
    status: () => Promise.resolve({ enabled: true, hubRunning: true, device: "here", chatsHere: 1, links: [] }),
    inbox: () => Promise.resolve({ messages: [], evicted: 0 }),
    peers: () => Promise.resolve([peer("a")]),
    send: () => new Promise<ChatReceipt>((resolve) => { take = resolve; }),
    link: () => Promise.reject(new Error("not in this test")),
    unlink: () => Promise.reject(new Error("not in this test")),
  };
  const open = () => renderHook(() => useChatState({ client, keptChatKey: "left-chat", keptDraftKey: "left-draft" }));
  const accepted: ChatReceipt = { msgId: "m-a", chat: "a", state: "delivered", detail: "" };
  localStorage.setItem("left-chat", "a");

  const first = open();
  await waitFor(() => expect(first.result.current.list).toHaveLength(1));
  act(() => first.result.current.setDraft("yes"));
  act(() => first.result.current.send());
  first.unmount();
  await act(async () => take(accepted));
  const second = open();
  await waitFor(() => expect(second.result.current.list).toHaveLength(1));
  expect(second.result.current.draft).toBe("");

  act(() => second.result.current.setDraft("again"));
  act(() => second.result.current.send());
  second.unmount();
  const third = open();
  await waitFor(() => expect(third.result.current.list).toHaveLength(1));
  expect(third.result.current.draft).toBe("again");
  expect(third.result.current.canSend).toBe(false);
  await act(async () => take(accepted));
  expect(third.result.current.draft).toBe("");
});

/** A client that counts its reads and holds nothing back, with one unread message. */
function counting(extra: Partial<ChatClient> = {}) {
  const read = { status: 0, summary: 0, inbox: 0, pages: 0 };
  let generation = "one";
  const client: ChatClient = {
    status: () => { read.status += 1; return Promise.resolve({ enabled: true, hubRunning: true, device: "here", chatsHere: 1, links: [] }); },
    inbox: () => { read.inbox += 1; return Promise.resolve({ messages: [], evicted: 0 }); },
    peers: () => Promise.resolve([peer("a")]),
    summary: () => { read.summary += 1; return Promise.resolve({ generation, unread: 1, evicted: 0 }); },
    inboxPage: () => {
      read.pages += 1;
      return Promise.resolve({ messages: [{ id: "m", chat: "a", from: "b", body: "hi", receivedMs: 1 }], evicted: 0, total: 1, next: null });
    },
    send: () => Promise.resolve({ msgId: "m-a", chat: "a", state: "sent", detail: "" }),
    link: () => Promise.reject(new Error("not in this test")),
    unlink: () => Promise.reject(new Error("not in this test")),
    ...extra,
  };
  return { client, read, arrive: () => { generation = "two"; } };
}

const tick = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

it("message bodies are read only while the inbox is open, and again when the generation changes", async () => {
  vi.useFakeTimers();
  try {
    const { client, read, arrive } = counting();
    const { result } = renderHook(() => useChatState({ client, keptChatKey: "g-chat", keptDraftKey: "g-draft" }));
    await tick(60_000);
    expect([read.inbox, read.pages]).toEqual([0, 0]);
    expect(result.current.inboxCount).toBe(1);
    act(() => result.current.setInboxOpen(true));
    await tick(0);
    expect([read.pages, result.current.inbox?.messages.length]).toEqual([1, 1]);
    await tick(6_000);
    expect(read.pages).toBe(1);
    arrive();
    await tick(3_000);
    expect(read.pages).toBe(2);
    act(() => result.current.setInboxOpen(false));
    await tick(60_000);
    expect(read.pages).toBe(2);
    expect(result.current.inbox?.messages).toEqual([]);
  } finally {
    vi.useRealTimers();
  }
});

it("a read that has not answered is not asked again, and does not hold up the others", async () => {
  vi.useFakeTimers();
  try {
    let asked = 0;
    const { client, read } = counting({ summary: () => { asked += 1; return new Promise(() => {}); } });
    renderHook(() => useChatState({ client, keptChatKey: "s-chat", keptDraftKey: "s-draft" }));
    await tick(12_000);
    expect(asked).toBe(1);
    expect(read.status).toBe(5);
  } finally {
    vi.useRealTimers();
  }
});

it("a later receipt is shown with the message it is about, read from where the last one ended", async () => {
  vi.useFakeTimers();
  try {
    const after: number[] = [];
    const { client } = counting({
      receipts: (from) => {
        after.push(from);
        return Promise.resolve(from < 2
          ? { updates: [{ seq: 2, msgId: "m-a", state: "picked-up", detail: "", by: "a" }], cursor: 2 }
          : { updates: [], cursor: 2 });
      },
    });
    const { result } = renderHook(() => useChatState({ client, keptChatKey: "r-chat", keptDraftKey: "r-draft" }));
    await tick(0);
    act(() => result.current.setSelectedId("a"));
    act(() => result.current.setDraft("yes"));
    act(() => result.current.send());
    await tick(3_000);
    expect(result.current.receiptUpdate?.state).toBe("picked-up");
    expect(after).toEqual([0, 2]);
  } finally {
    vi.useRealTimers();
  }
});

it("a later word on one chat's message is never shown under another chat", async () => {
  vi.useFakeTimers();
  try {
    let update: { seq: number; msgId: string; state: string; detail: string; by: string } | null = null;
    const { client } = counting({
      peers: () => Promise.resolve([peer("a"), peer("b")]),
      send: (target) => Promise.resolve({ msgId: `m-${target}`, chat: target, state: "sent", detail: "" }),
      receipts: () => Promise.resolve({ updates: update ? [update] : [], cursor: update ? 1 : 0 }),
    });
    const { result } = renderHook(() => useChatState({ client, keptChatKey: "x-chat", keptDraftKey: "x-draft" }));
    await tick(0);
    for (const id of ["a", "b"]) {
      act(() => result.current.setSelectedId(id));
      act(() => result.current.setDraft("yes"));
      act(() => result.current.send());
      await tick(0);
    }
    update = { seq: 1, msgId: "m-a", state: "picked-up", detail: "", by: "a" };
    await tick(3_000);
    expect([result.current.receipt?.msgId, result.current.receiptUpdate]).toEqual(["m-b", null]);
    act(() => result.current.setSelectedId("a"));
    expect([result.current.receipt?.msgId, result.current.receiptUpdate?.msgId]).toEqual(["m-a", "m-a"]);
  } finally {
    vi.useRealTimers();
  }
});
