// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useDeviceKeySync, type DeviceKeySyncClient } from "../src/device-key-sync.js";

afterEach(cleanup);

const host = (over: Partial<DeviceKeySyncClient<{ keyEnrolled: boolean }, never>> = {}) => ({
  status: async () => ({ keyEnrolled: false }),
  peers: async () => [],
  consent: async () => undefined,
  createKey: async (): Promise<unknown> => { throw "sync_key_elsewhere: Another computer made the key"; },
  replaceKey: vi.fn(async (): Promise<unknown> => undefined),
  requestKey: async () => ({ code: "" }),
  acceptKey: async () => ({}),
  showRequest: async () => ({ label: null, device: "", code: "" }),
  approveKey: async () => undefined,
  revoke: async () => ({ notified: true }),
  ...over,
});

async function mounted(client: DeviceKeySyncClient<{ keyEnrolled: boolean }, never>) {
  const hook = renderHook(() => useDeviceKeySync(client));
  await act(async () => undefined);
  return hook.result;
}

it("replaces no key unless another computer was found to hold it", async () => {
  const client = host();
  const result = await mounted(client);
  await act(async () => result.current.replaceKey());
  expect(client.replaceKey).not.toHaveBeenCalled();

  await act(async () => result.current.createKey());
  expect(result.current.keyElsewhere).toBe(true);
  await act(async () => result.current.load());
  expect(result.current.keyElsewhere).toBe(false);
  await act(async () => result.current.replaceKey());
  expect(client.replaceKey).not.toHaveBeenCalled();
});

it("sends one replacement for a double press, and another only after a failed one", async () => {
  let refuse!: (reason: string) => void;
  let answer!: () => void;
  const replaceKey = vi.fn(() => new Promise<unknown>((resolve, reject) => { answer = () => resolve(undefined); refuse = reject; }));
  const result = await mounted(host({ replaceKey }));
  await act(async () => result.current.createKey());

  act(() => { result.current.replaceKey(); result.current.replaceKey(); });
  act(() => result.current.replaceKey());
  expect(replaceKey).toHaveBeenCalledTimes(1);

  await act(async () => refuse("no answer"));
  expect(result.current.error).toBe("no answer");
  act(() => result.current.replaceKey());
  expect(replaceKey).toHaveBeenCalledTimes(2);

  await act(async () => answer());
  expect(result.current.notice).toBe("keyMade");
  expect(result.current.keyElsewhere).toBe(false);
});
