// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { notSavedText } from "../src/host-settings.js";
import { useOwnerPinEntry } from "../src/owner-pin-logic.js";
import { useProtectedPinAsk, type ProtectedAsk } from "../src/pin-rows-logic.js";
import { decisionPin, useRemoteApprovals, type RemoteApproval, type RemoteApprovalsClient } from "../src/remote-approvals-logic.js";
import { useCapDraft, useSecureBox } from "../src/secure-box-logic.js";

afterEach(cleanup);

it("sends a PIN only with an approval", () => {
  expect(decisionPin(true, "1234")).toBe("1234");
  expect(decisionPin(true)).toBe("");
  expect(decisionPin(false, "1234")).toBeNull();
});

it("approves only with a PIN typed, and not an unlock without a PIN set", async () => {
  const unlock = { id: "1", kind: "session", scope: "unlock" } as RemoteApproval;
  const decideUnlock = vi.fn(async () => undefined);
  const items = [unlock];
  const client: RemoteApprovalsClient = {
    pending: async () => ({ items }),
    decide: async () => undefined,
    decideUnlock,
    pinStatus: async () => ({ set: false }),
    poll: () => () => undefined,
  };
  const words = { shapeError: "bad", noPinSetError: "set one" };
  const { result } = renderHook(() => useRemoteApprovals(client, words));
  await waitFor(() => expect(result.current.lacksPin(unlock)).toBe(true));
  act(() => result.current.approve(unlock));
  expect(decideUnlock).not.toHaveBeenCalled();
  act(() => result.current.setPin("1", "1234"));
  expect(result.current.canApprove(unlock)).toBe(true);
  await act(async () => result.current.approve(unlock));
  expect(decideUnlock).toHaveBeenCalledWith(unlock, true, "1234");
});

it("sends no second decision while one is on its way", async () => {
  const first = { id: "1", kind: "session", scope: "terminal" } as RemoteApproval;
  const second = { id: "2", kind: "session", scope: "terminal" } as RemoteApproval;
  let answered!: () => void;
  const decide = vi.fn(() => new Promise<void>((resolve) => { answered = resolve; }));
  const items = [first, second];
  const client: RemoteApprovalsClient = {
    pending: async () => ({ items }),
    decide,
    decideUnlock: async () => undefined,
    pinStatus: async () => ({ set: true }),
    poll: () => () => undefined,
  };
  const { result } = renderHook(() => useRemoteApprovals(client, { shapeError: "bad", noPinSetError: "set one" }));
  await waitFor(() => expect(result.current.items).toHaveLength(2));
  expect(result.current.canDecide).toBe(true);
  act(() => result.current.setPin("2", "5678"));
  act(() => result.current.decide(first, false));
  expect(result.current.canDecide).toBe(false);
  expect(result.current.canApprove(second)).toBe(false);
  act(() => result.current.approve(second));
  expect(decide).toHaveBeenCalledTimes(1);
  await act(async () => answered());
  await waitFor(() => expect(result.current.canDecide).toBe(true));
  expect(result.current.canApprove(second)).toBe(true);
});

it("says there was no answer, else the reason", () => {
  const words = { noAnswer: "none", notSaved: (why: string | undefined) => `no: ${why}` };
  expect(notSavedText(null, words)).toBe("none");
  expect(notSavedText({ status: "pending" }, words)).toBe("none");
  expect(notSavedText({ status: "denied" }, words)).toBe("no: denied");
  expect(notSavedText({ status: "denied", reason: "r" }, words)).toBe("no: r");
});

it("sends a typed PIN once and nothing for an empty field", async () => {
  const send = vi.fn();
  const { result } = renderHook(() => useOwnerPinEntry(async () => true));
  await act(async () => undefined);
  act(() => result.current.submit(send));
  expect(send).not.toHaveBeenCalled();
  act(() => result.current.setPin("1234"));
  expect(result.current.ready).toBe(true);
  act(() => result.current.submit(send));
  expect(send).toHaveBeenCalledWith("1234");
  expect(result.current.pin).toBe("");
});

it("saves a cap only once it differs from the saved one", () => {
  const words = { capInvalid: "bad", noAmount: "none" };
  const { result } = renderHook(() => useCapDraft({ cap: 500 }, () => undefined, "cap", words));
  expect(result.current.shownText).toBe("$5.00");
  expect(result.current.canSave).toBe(false);
  act(() => result.current.setDraft("$5.00"));
  expect(result.current.canSave).toBe(false);
  act(() => result.current.setDraft("6"));
  expect(result.current.canSave).toBe(true);
});

it("forgets an approval's PIN once a decision is sent, before the host answers", async () => {
  const first = { id: "1", kind: "session", scope: "terminal" } as RemoteApproval;
  const second = { id: "2", kind: "session", scope: "terminal" } as RemoteApproval;
  const decide = vi.fn(() => new Promise<void>(() => undefined));
  const items = [first, second];
  const client: RemoteApprovalsClient = {
    pending: async () => ({ items }),
    decide,
    decideUnlock: async () => undefined,
    pinStatus: async () => ({ set: true }),
    poll: () => () => undefined,
  };
  const { result } = renderHook(() => useRemoteApprovals(client, { shapeError: "bad", noPinSetError: "set one" }));
  await waitFor(() => expect(result.current.items).toHaveLength(2));
  act(() => { result.current.setPin("1", "1234"); result.current.setPin("2", "5678"); });
  act(() => result.current.approve(first));
  expect(decide).toHaveBeenCalledWith(first, true, "1234");
  expect(result.current.pins).toEqual({ "1": "", "2": "5678" });
  act(() => result.current.decide(second, false));
  expect(result.current.pins).toEqual({ "1": "", "2": "" });
});

it("clears the typed PIN and leaves PIN setting before the card is closed", async () => {
  const { result } = renderHook(() => useOwnerPinEntry(async () => true));
  await act(async () => undefined);
  act(() => { result.current.setSettingPin(true); result.current.setPin("1234"); });
  const close = vi.fn();
  act(() => result.current.cancel(close));
  expect(close).toHaveBeenCalledTimes(1);
  expect(result.current.pin).toBe("");
  expect(result.current.settingPin).toBe(false);
});

it("keeps no PIN from a closed card, nor from one ask to the next", async () => {
  let show!: (ask: ProtectedAsk | null) => void;
  const send = vi.fn(async () => undefined);
  const subscribe = (next: typeof show) => { show = next; return () => undefined; };
  const { result } = renderHook(() => useProtectedPinAsk({ subscribe, submit: send, errorText: String }));
  const ask: ProtectedAsk = { key: "k", value: true, problem: null };
  act(() => show(ask));
  act(() => result.current.setPin("1234"));
  act(() => result.current.close());
  expect(result.current.ask).toBeNull();
  expect(result.current.pin).toBe("");
  act(() => show(ask));
  act(() => result.current.setPin("1234"));
  act(() => show({ ...ask, key: "other" }));
  expect(result.current.pin).toBe("");
  expect(send).not.toHaveBeenCalled();
});

it("keeps no PIN from a cancelled secure box form", () => {
  const keys = { tools: "t", logins: "l", payments: "p", managers: "m", autoCap: "a", monthCap: "c", spot: "s" };
  const client = { list: async () => ({ items: [] }) } as never;
  const labels = {} as never;
  const { result } = renderHook(() => useSecureBox({ s: {}, keys, client, errorText: String, labels }));
  act(() => result.current.open("login"));
  act(() => result.current.setPin("1234"));
  act(() => result.current.reset());
  expect(result.current.mode).toBeNull();
  expect(result.current.pin).toBe("");
});
