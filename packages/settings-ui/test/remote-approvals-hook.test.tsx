// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useRemoteApprovals, type RemoteApproval, type RemoteApprovalsClient } from "../src/remote-approvals-logic.js";

afterEach(cleanup);

const words = { shapeError: "bad", noPinSetError: "set one" };
const unlock = { id: "1", kind: "session", scope: "unlock" } as RemoteApproval;

it("keeps \"wrong PIN\" after the list was read again, until the next decision", async () => {
  const answers = [() => Promise.reject("pin_wrong: Wrong PIN"), () => Promise.resolve()];
  const pending = vi.fn(async () => ({ items: [unlock] }));
  const client: RemoteApprovalsClient = {
    pending,
    decide: async () => undefined,
    decideUnlock: () => answers.shift()!(),
    pinStatus: async () => ({ set: true }),
    poll: () => () => undefined,
  };
  const { result } = renderHook(() => useRemoteApprovals(client, words));
  await waitFor(() => expect(result.current.items).toHaveLength(1));

  act(() => result.current.decide(unlock, true, "0000"));
  await waitFor(() => expect(result.current.busy).toBeNull());
  await waitFor(() => expect(pending).toHaveBeenCalledTimes(2));
  await act(async () => undefined);
  expect(result.current.error).toBe("Wrong PIN");

  act(() => result.current.decide(unlock, true, "1234"));
  expect(result.current.error).toBeNull();
  await waitFor(() => expect(pending).toHaveBeenCalledTimes(3));
  await act(async () => undefined);
  expect(result.current.error).toBeNull();
});

it("shows a failed read over \"wrong PIN\", and drops \"wrong PIN\" with its request", async () => {
  let list = (): Promise<unknown> => Promise.resolve({ items: [unlock] });
  const client: RemoteApprovalsClient = {
    pending: () => list(),
    decide: async () => undefined,
    decideUnlock: () => Promise.reject("pin_wrong: Wrong PIN"),
    pinStatus: async () => ({ set: true }),
    poll: () => () => undefined,
  };
  const { result } = renderHook(() => useRemoteApprovals(client, words));
  await waitFor(() => expect(result.current.items).toHaveLength(1));
  act(() => result.current.decide(unlock, true, "0000"));
  await waitFor(() => expect(result.current.error).toBe("Wrong PIN"));

  list = () => Promise.reject("host gone");
  act(() => result.current.load());
  await waitFor(() => expect(result.current.error).toBe("host gone"));

  list = () => Promise.resolve({ items: [] });
  act(() => result.current.load());
  await waitFor(() => expect(result.current.items).toHaveLength(0));
  await waitFor(() => expect(result.current.error).toBeNull());
});
