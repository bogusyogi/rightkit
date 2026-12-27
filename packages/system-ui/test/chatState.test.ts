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
