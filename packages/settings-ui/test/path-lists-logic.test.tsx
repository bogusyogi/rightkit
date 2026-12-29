// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it } from "vitest";
import {
  useBlockedApps,
  type BlockedAppsClient,
  type FileDrop,
  type PickedApp,
} from "../src/path-lists-logic.js";

afterEach(() => cleanup());

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("useBlockedApps", () => {
  it("merges concurrent drops resolving out of order without clobbering either addition", async () => {
    const first = deferred<PickedApp>();
    const second = deferred<PickedApp>();
    let onDrop: ((event: FileDrop) => void) | undefined;

    const client: BlockedAppsClient = {
      choose: async () => null,
      identify: (path) => (path === "/apps/first.app" ? first.promise : second.promise),
      onDragDrop: async (handler) => {
        onDrop = handler;
        return () => {
          onDrop = undefined;
        };
      },
    };

    const { result } = renderHook(() => {
      const [s, setS] = useState<Record<string, unknown>>({ blocked: ["com.existing"] });
      const set = (k: string, value: unknown) => setS((prev) => ({ ...prev, [k]: value }));
      return useBlockedApps({ s, set, k: "blocked", client });
    });

    await act(async () => {
      await Promise.resolve();
    });
    expect(onDrop).toBeTypeOf("function");

    act(() => {
      onDrop?.({ type: "drop", paths: ["/apps/first.app"] });
      onDrop?.({ type: "drop", paths: ["/apps/second.app"] });
    });

    await act(async () => {
      second.resolve({ id: "com.second", name: "Second" });
      await Promise.resolve();
    });
    expect(result.current.list).toEqual(["com.existing", "com.second"]);

    await act(async () => {
      first.resolve({ id: "com.first", name: "First" });
      await Promise.resolve();
    });
    expect(result.current.list).toEqual(["com.existing", "com.second", "com.first"]);
  });

  it("does not resurrect an app removed while a drop identification is in flight", async () => {
    const pendingDrop = deferred<PickedApp>();
    let onDrop: ((event: FileDrop) => void) | undefined;

    const client: BlockedAppsClient = {
      choose: async () => null,
      identify: () => pendingDrop.promise,
      onDragDrop: async (handler) => {
        onDrop = handler;
        return () => {
          onDrop = undefined;
        };
      },
    };

    const { result } = renderHook(() => {
      const [s, setS] = useState<Record<string, unknown>>({
        blocked: JSON.stringify(["com.keep", "com.remove"]),
      });
      const set = (k: string, value: unknown) => setS((prev) => ({ ...prev, [k]: value }));
      return { hook: useBlockedApps({ s, set, k: "blocked", client }), raw: s.blocked };
    });

    await act(async () => {
      await Promise.resolve();
    });

    act(() => {
      onDrop?.({ type: "drop", paths: ["/apps/new.app"] });
    });

    act(() => {
      result.current.hook.remove("com.remove");
    });
    expect(result.current.hook.list).toEqual(["com.keep"]);
    expect(result.current.raw).toBe(JSON.stringify(["com.keep"]));

    await act(async () => {
      pendingDrop.resolve({ id: "com.added", name: "Added" });
      await Promise.resolve();
    });
    expect(result.current.hook.list).toEqual(["com.keep", "com.added"]);
    expect(result.current.raw).toBe(JSON.stringify(["com.keep", "com.added"]));
  });

  it("preserves a picker addition made while a drop identification is in flight", async () => {
    const pendingDrop = deferred<PickedApp>();
    const pendingPick = deferred<PickedApp | null>();
    let onDrop: ((event: FileDrop) => void) | undefined;

    const client: BlockedAppsClient = {
      choose: () => pendingPick.promise,
      identify: () => pendingDrop.promise,
      onDragDrop: async (handler) => {
        onDrop = handler;
        return () => {
          onDrop = undefined;
        };
      },
    };

    const { result } = renderHook(() => {
      const [s, setS] = useState<Record<string, unknown>>({ blocked: ["com.initial"] });
      const set = (k: string, value: unknown) => setS((prev) => ({ ...prev, [k]: value }));
      return useBlockedApps({ s, set, k: "blocked", client });
    });

    await act(async () => {
      await Promise.resolve();
    });

    act(() => {
      onDrop?.({ type: "drop", paths: ["/apps/dropped.app"] });
      result.current.add();
    });

    await act(async () => {
      pendingPick.resolve({ id: "com.picked", name: "Picked" });
      await Promise.resolve();
    });
    expect(result.current.list).toEqual(["com.initial", "com.picked"]);

    await act(async () => {
      pendingDrop.resolve({ id: "com.dropped", name: "Dropped" });
      await Promise.resolve();
    });
    expect(result.current.list).toEqual(["com.initial", "com.picked", "com.dropped"]);
  });

  it("sends an app again when the host never published it, and not when it did", async () => {
    const sent: unknown[] = [];
    const client: BlockedAppsClient = {
      choose: async () => ({ id: "com.new", name: "New" }),
      identify: async () => ({ id: "com.new", name: "New" }),
      onDragDrop: async () => () => undefined,
    };
    // The first save fails: the published list stays as it was.
    const { result } = renderHook(() => {
      const [s, setS] = useState<Record<string, unknown>>({ blocked: ["com.old"] });
      const set = (k: string, value: unknown) => {
        sent.push(value);
        if (sent.length > 1) setS((prev) => ({ ...prev, [k]: value }));
      };
      return useBlockedApps({ s, set, k: "blocked", client });
    });
    const pick = () => act(async () => { result.current.add(); await Promise.resolve(); });
    await pick();
    expect(result.current.list).toEqual(["com.old"]);
    await pick();
    expect(result.current.list).toEqual(["com.old", "com.new"]);
    await pick();
    expect(sent).toHaveLength(2);
  });
});
