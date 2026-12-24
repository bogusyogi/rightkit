// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { useBrowserLogins, useLiveSession, type BrowserLoginsClient } from "../src/browserLogins.js";
import { useNeedsYou, type NeedsClient } from "../src/needsYou.js";
import { useInbox, type InboxClient, type InboxItem } from "../src/inbox.js";

afterEach(cleanup);

it("keeps a failed inbox action after the list is read again", async () => {
  let reads = 0;
  const client = {
    list: () => { reads += 1; return Promise.resolve({ items: [], truncated: false }); },
    status: () => new Promise(() => {}),
    dismiss: () => Promise.reject(new Error("cannot dismiss")),
  } as unknown as InboxClient;
  const { result } = renderHook(() => useInbox(client));
  await waitFor(() => expect(result.current.loaded).toBe(true));
  await act(async () => result.current.dismiss({ id: "i1" } as InboxItem));
  await waitFor(() => expect(reads).toBe(2));
  expect(result.current.error?.message).toContain("cannot dismiss");
});

const browser = (over: Partial<BrowserLoginsClient>): BrowserLoginsClient => ({
  pending: () => Promise.resolve([]),
  sessions: () => Promise.resolve([]),
  rows: <T,>(answer: unknown) => answer as T[],
  challenge: () => Promise.resolve({ nonce: "n" }),
  approve: () => Promise.resolve(),
  deny: () => Promise.resolve(),
  frame: () => Promise.resolve(null),
  input: () => Promise.resolve(),
  done: () => Promise.resolve(),
  ...over,
});

it("keeps a failed deny after the sign-ins are read again", async () => {
  let reads = 0;
  const client = browser({
    pending: () => { reads += 1; return Promise.resolve([]); },
    deny: () => Promise.reject(new Error("cannot deny")),
  });
  const devices = [{ id: "d1", name: "Mac" }];
  const { result } = renderHook(() => useBrowserLogins(client, devices));
  await waitFor(() => expect(result.current.logins.d1).toBeDefined());
  await act(async () => result.current.deny("d1", { id: "r1", sites: [], reason: "", chat: "" }));
  await waitFor(() => expect(reads).toBe(2));
  expect(result.current.logins.d1.problem).toEqual({ kind: "text", text: expect.stringContaining("cannot deny") });
});

it("keeps a failed Done on the live page while pictures keep arriving, and leaves the view open", async () => {
  let frames = 0;
  let closed = 0;
  const client = browser({
    frame: () => { frames += 1; return Promise.resolve(null); },
    done: () => Promise.reject(new Error("cannot finish")),
  });
  const { result } = renderHook(() => useLiveSession(client, "d1", "s1", () => { closed += 1; }));
  await act(async () => result.current.finish());
  const seen = frames;
  await waitFor(() => expect(frames).toBeGreaterThan(seen + 1), { timeout: 3000 });
  expect(result.current.problem).toEqual({ kind: "text", text: expect.stringContaining("cannot finish") });
  expect(closed).toBe(0);
});

it("drops a failed resume once the agent runs again", async () => {
  let stopped = true;
  const client = {
    agentState: () => Promise.resolve({ stopped }),
    approvals: () => new Promise(() => {}),
    list: () => Promise.resolve({ requests: [] }),
    agentResume: () => Promise.reject(new Error("cannot resume")),
  } as unknown as NeedsClient;
  const { result } = renderHook(() => useNeedsYou(client));
  await waitFor(() => expect(result.current.stopped).toBe(true));
  await act(async () => result.current.resume());
  expect(result.current.error).not.toBeNull();
  stopped = false;
  await act(async () => result.current.finished());
  await waitFor(() => expect(result.current.error).toBeNull());
});
