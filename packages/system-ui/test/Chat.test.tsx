// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ChatView, type ChatClient, type ChatLabels, type ChatPeer, type ChatReceipt } from "../src/views/Chat.js";

// Node's own `localStorage` hides the page's.
vi.stubGlobal("localStorage", (globalThis as unknown as { jsdom: { window: Window } }).jsdom.window.localStorage);

afterEach(() => {
  cleanup();
  localStorage.clear();
});

const phrases = new Set(["ageDays", "ageHours", "ageMinutes", "ageSeconds", "chatsOn", "evicted", "lastReachedAgo", "lastSeenAgo",
  "linkOffline", "linkReached", "linked", "messageMeta", "messageTo", "unlinkTitle", "unlinked"]);
const labels = new Proxy({} as ChatLabels, {
  get: (_, key) => (phrases.has(String(key)) ? (...parts: unknown[]) => [key, ...parts].map(String).join(" ") : String(key)),
});

const peer = (id: string): ChatPeer => ({
  id, name: `chat ${id}`, display: id, device: "here", local: true, kind: "claude", state: "idle", liveness: "live",
  updatedMs: null, folder: "", account: "",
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
  render(<ChatView client={client} labels={labels} icons={{ search: null, open: null, closed: null }} kindName={(kind) => kind}
    keptChatKey="chat" keptDraftKey="draft" />);
  await screen.findByText("chat a");
  const box = () => screen.getByLabelText<HTMLTextAreaElement>("messageText");
  const sendButton = () => screen.getByRole<HTMLButtonElement>("button", { name: /^(send|sending)$/ });
  return {
    choose: (id: string) => fireEvent.click(screen.getByText(`chat ${id}`)),
    write: (text: string) => fireEvent.change(box(), { target: { value: text } }),
    draft: () => box().value,
    sendButton,
    settle: async (id: string, how: "took" | "failed", what: string) => {
      const pending = open.get(id);
      if (!pending) throw new Error(`nothing was sent to ${id}`);
      await act(async () => pending[how](what));
    },
  };
}

it("the outcome of a send is shown with the chat it went to, and the draft of another chat stays", async () => {
  const chats = await openChats();
  chats.choose("a");
  chats.write("yes");
  fireEvent.click(chats.sendButton());
  chats.choose("b");
  await chats.settle("a", "took", "delivered");
  expect(screen.queryByText(/detail a/)).toBeNull();
  expect(chats.draft()).toBe("yes");
  chats.choose("a");
  expect(screen.getByText(/detail a/)).toBeTruthy();
});

it("a slow send to one chat does not hold up another, and its late error is kept for its own chat", async () => {
  const chats = await openChats();
  chats.choose("a");
  chats.write("first");
  fireEvent.click(chats.sendButton());
  expect(chats.sendButton().disabled).toBe(true);
  chats.choose("b");
  chats.write("second");
  expect(chats.sendButton().disabled).toBe(false);
  fireEvent.click(chats.sendButton());
  await chats.settle("b", "took", "delivered");
  expect(chats.draft()).toBe("");
  await chats.settle("a", "failed", "ssh is gone");
  expect(screen.queryByText(/ssh is gone/)).toBeNull();
  chats.choose("a");
  expect(screen.getByText(/ssh is gone/)).toBeTruthy();
});
