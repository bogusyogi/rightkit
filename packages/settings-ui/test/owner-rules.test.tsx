// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { notSavedText } from "../src/host-settings.js";
import { useOwnerPinEntry } from "../src/owner-pin-logic.js";
import { decisionPin, useRemoteApprovals, type RemoteApproval, type RemoteApprovalsClient } from "../src/remote-approvals-logic.js";
import { useCapDraft } from "../src/secure-box-logic.js";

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
