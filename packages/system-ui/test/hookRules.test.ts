// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { useCleanupScreen } from "../src/cleanupScreen.js";
import { useDevicesPage, usePeerRunGrants, type DevicesRun } from "../src/devicesPage.js";
import { configureSystemHost, type SystemHost } from "../src/host.js";
import { SystemLabelsProvider, type SystemLabels } from "../src/labels.js";
import { useStanding } from "../src/standing.js";
import { useStorageScreen } from "../src/storageScreen.js";

afterEach(cleanup);

const words: unknown = new Proxy(() => "word", { get: (_target, key) => (key === Symbol.toPrimitive ? () => "word" : words) });
const wrapper = ({ children }: { children?: ReactNode }) =>
  createElement(SystemLabelsProvider, { labels: words as SystemLabels }, children);
const never = () => new Promise<never>(() => {});

/** A host that answers only what is listed; every other read stays open. */
function host(answers: Record<string, unknown>) {
  const client = new Proxy({}, { get: (_target, key: string) => answers[key] ?? never });
  configureSystemHost({ client, apps: client, subscribe: never, appName: "App", storagePrefix: "test." } as unknown as SystemHost);
}

it("selects and opens only rows that take action, a listed folder in place and anything else in the file manager", async () => {
  const dir = { path: "/d", name: "dd", is_dir: true, bytes: 3 };
  const file = { path: "/f", name: "f", is_dir: false, bytes: 2 };
  const rest = { path: "/rest", name: "rest", is_dir: true, bytes: 1, summary: true };
  const folder = { path: "/", root: "/", rows: [dir, file, rest], scanned_at: 1, root_label: "root" };
  const children = vi.fn(never);
  const finderOpen = vi.fn(async () => {});
  host({
    volumes: async () => [],
    scanStatus: async () => ({ running: false }),
    lastScan: async () => folder,
    searchChanged: async () => ({ rows: [dir], undated: 0 }),
    children,
    finderOpen,
  });
  const { result } = renderHook(() => useStorageScreen({ autoScan: false, scanOn: false }), { wrapper });
  await waitFor(() => expect(result.current.folder).not.toBeNull());

  act(() => result.current.selectRow(rest));
  expect(result.current.selected).toBeNull();
  act(() => result.current.selectRow(file));
  expect(result.current.selected).toBe("/f");

  act(() => result.current.activateRow(rest));
  expect(children).not.toHaveBeenCalled();
  expect(finderOpen).not.toHaveBeenCalled();
  await act(async () => result.current.activateRow(file));
  expect(finderOpen).toHaveBeenLastCalledWith("/f");
  await act(async () => result.current.activateRow(dir));
  expect(children).toHaveBeenCalledWith("/d");
  expect(finderOpen).toHaveBeenCalledTimes(1);

  act(() => result.current.setQuery("dd"));
  await waitFor(() => expect(result.current.results).not.toBeNull());
  await act(async () => result.current.activateRow(dir));
  expect(finderOpen).toHaveBeenLastCalledWith("/d");
  expect(children).toHaveBeenCalledTimes(1);
});

it("blocks a rescan and words the network notice from the chosen volume", async () => {
  const volume = (mount_point: string, kind: "local" | "network", state: "ok" | "not responding") =>
    ({ name: mount_point, mount_point, kind, state, internal: mount_point === "/", disk_image: false });
  const scan = vi.fn(never);
  host({
    volumes: async () => [volume("/", "local", "ok"), volume("/share", "network", "ok"), volume("/gone", "network", "not responding")],
    scanStatus: async () => ({ running: false }),
    lastScan: async () => null,
    scan,
  });
  const { result, rerender } = renderHook(({ scanOn }) => useStorageScreen({ autoScan: false, scanOn }), { wrapper, initialProps: { scanOn: true } });
  await waitFor(() => expect(result.current.opening).toBe(false));
  expect([result.current.rescanBlocked, result.current.networkNotice]).toEqual([false, null]);

  act(() => result.current.chooseVolume("/share"));
  expect([result.current.rescanBlocked, result.current.networkNotice]).toEqual([false, { answering: true }]);
  act(() => result.current.chooseVolume("/gone"));
  expect([result.current.rescanBlocked, result.current.networkNotice]).toEqual([true, { answering: false }]);
  expect(scan).not.toHaveBeenCalled();

  rerender({ scanOn: false });
  expect([result.current.rescanBlocked, result.current.networkNotice]).toEqual([true, null]);
  rerender({ scanOn: true });
  act(() => result.current.chooseVolume("/"));
  expect(scan).toHaveBeenCalledTimes(1);
  expect([result.current.scanning, result.current.rescanBlocked]).toEqual([true, true]);
});

it("pages a long group until every row shows", () => {
  host({});
  const { result } = renderHook(() => useCleanupScreen({ autoScan: false, notes: {} as never }));
  expect([result.current.heading, result.current.partial]).toEqual(["looking", false]);
  expect(result.current.pageMore("a", 200)).toBeNull();
  expect(result.current.pageMore("a", 450)).toMatchObject({ shown: 200, next: 200 });
  act(() => result.current.pageMore("a", 450)!.show());
  expect(result.current.pageMore("a", 450)).toMatchObject({ shown: 400, next: 50 });
  expect(result.current.pageMore("b", 450)).toMatchObject({ shown: 200 });
  act(() => result.current.pageMore("a", 450)!.show());
  expect(result.current.pageMore("a", 450)).toBeNull();
});

it("adds an owner address only when one is typed and nothing else is running", () => {
  const add = vi.fn(never);
  const client = { schedules: never, ownerAddresses: never, rules: never, addOwnerAddress: add } as never;
  const { result } = renderHook(() => useStanding(client));
  expect(result.current.canAdd).toBe(false);
  act(() => result.current.setTyped("  "));
  expect(result.current.canAdd).toBe(false);
  act(() => result.current.setTyped(" a@b.c "));
  expect(result.current.canAdd).toBe(true);
  act(() => result.current.addOwner());
  expect(add).toHaveBeenCalledWith("a@b.c");
  expect(result.current.canAdd).toBe(false);
});

it("offers to join only once something is pasted", () => {
  const client = { list: never, ownerKeys: never, pending: never } as never;
  const { result } = renderHook(() => useDevicesPage({
    client, owner: {} as never, labels: {} as never, keyKinds: [], joinToken: (text) => text,
    isListenOff: () => false, turnOnListen: never, onPairingRequest: () => () => {},
  }));
  expect(result.current.canJoin).toBe(false);
  act(() => result.current.setPasted("   "));
  expect(result.current.canJoin).toBe(false);
  act(() => result.current.setPasted("token"));
  expect(result.current.canJoin).toBe(true);
});

it("reads the peer-run grants again only after a revoke went through", async () => {
  const grant = { deviceId: "d" };
  const peerRunGrants = vi.fn().mockResolvedValueOnce({ grants: [grant] }).mockResolvedValue({ grants: [] });
  let revoked!: () => void;
  const peerRunRevoke = vi.fn()
    .mockImplementationOnce(() => new Promise<void>((resolve) => { revoked = resolve; }))
    .mockRejectedValue("refused");
  const failures: unknown[] = [];
  const run: DevicesRun = (work) => work().then(() => {}, (error: unknown) => { failures.push(error); });
  const client = { peerRunGrants, peerRunRevoke } as never;
  const { result } = renderHook(() => usePeerRunGrants(client));
  await waitFor(() => expect(result.current.grants).toEqual([grant]));

  act(() => result.current.revoke("d", run));
  expect(peerRunRevoke).toHaveBeenCalledWith("d");
  expect(peerRunGrants).toHaveBeenCalledTimes(1);
  await act(async () => revoked());
  expect(peerRunGrants).toHaveBeenCalledTimes(2);
  await waitFor(() => expect(result.current.grants).toEqual([]));

  await act(async () => result.current.revoke("d", run));
  expect(failures).toEqual(["refused"]);
  expect(peerRunGrants).toHaveBeenCalledTimes(2);
});
