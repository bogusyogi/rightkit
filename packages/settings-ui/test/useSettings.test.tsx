// @vitest-environment jsdom
import { act, cleanup, render, renderHook, waitFor } from "@testing-library/react";
import { StrictMode, useEffect } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { useSettings } from "../src/useSettings.js";
import type { SettingsBackend, SettingsSnapshot, SettingsValues } from "../src/types.js";

afterEach(cleanup);

/** A backend whose first load() is held open until `releaseLoad` is called. */
function slowLoadBackend(stored: SettingsValues, failPatch = false) {
  let revision = 1;
  let releaseLoad!: () => void;
  let first = true;
  let loads = 0;
  const snapshot = (): SettingsSnapshot => ({ values: { ...stored }, revision });
  const backend: SettingsBackend = {
    load: () => {
      loads += 1;
      if (!first) return Promise.resolve(snapshot());
      first = false;
      const before = snapshot();
      return new Promise((resolve) => (releaseLoad = () => resolve(before)));
    },
    patch: async (p) => {
      if (failPatch) throw new Error("disk full");
      for (const [k, v] of Object.entries(p)) {
        if (v === null) delete stored[k];
        else stored[k] = v;
      }
      revision += 1;
      return snapshot();
    },
  };
  return { backend, releaseLoad: () => releaseLoad(), loads: () => loads };
}

describe("useSettings reload against pending writes", () => {
  it("a load that finishes while a write is pending does not overwrite the written value", async () => {
    const { backend, releaseLoad } = slowLoadBackend({ theme: "light", size: 1 });
    const { result } = renderHook(() => useSettings(backend, { initial: { values: { theme: "light" }, revision: 1 } }));
    let write!: Promise<void>;
    act(() => {
      write = result.current.set("theme", "dark");
    });
    expect(result.current.values.theme).toBe("dark");
    await act(async () => {
      releaseLoad(); // the mount-time load answers with the state from before the write
      await write;
    });
    await waitFor(() => expect(result.current.saving).toBe(false));
    expect(result.current.values).toEqual({ theme: "dark", size: 1 });
  });

  it("a skipped load is repeated after a failed write, so the stored values still arrive", async () => {
    const { backend, releaseLoad, loads } = slowLoadBackend({ theme: "light", size: 1 }, true);
    const { result } = renderHook(() => useSettings(backend, { initial: { values: { theme: "light" }, revision: 1 } }));
    let write!: Promise<void>;
    act(() => {
      write = result.current.set("theme", "dark");
    });
    await act(async () => {
      releaseLoad();
      await write;
    });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "light", size: 1 }));
    expect(result.current.error).toBe("disk full");
    expect(loads()).toBe(2);
  });
});

/** A promise the test settles by hand. */
function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** An immediate backend recording patch revisions. */
function immediateBackend(values: SettingsValues, revision: number) {
  const patchRevisions: (number | undefined)[] = [];
  let rev = revision;
  const backend: SettingsBackend = {
    load: () => Promise.resolve({ values: { ...values }, revision: rev }),
    patch: (p, expected) => {
      patchRevisions.push(expected);
      for (const [k, v] of Object.entries(p)) {
        if (v === null) delete values[k];
        else values[k] = v;
      }
      rev += 1;
      return Promise.resolve({ values: { ...values }, revision: rev });
    },
  };
  return { backend, patchRevisions };
}

describe("useSettings backend switch (generation ownership)", () => {
  it("a delayed load and load-error from backend A never change backend B, and B patches use B's revision", async () => {
    const aLoad = deferred<SettingsSnapshot>();
    const a: SettingsBackend = { load: () => aLoad.promise, patch: () => Promise.reject(new Error("unused")) };
    const b = immediateBackend({ theme: "b" }, 7);
    const { result, rerender } = renderHook(({ bk }: { bk: SettingsBackend }) => useSettings(bk), { initialProps: { bk: a } });
    rerender({ bk: b.backend });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "b" }));
    await act(async () => {
      aLoad.reject(new Error("a is gone"));
      await aLoad.promise.catch(() => {});
    });
    expect(result.current.values).toEqual({ theme: "b" });
    expect(result.current.error).toBeNull();
    await act(async () => {
      await result.current.set("theme", "b2");
    });
    expect(b.patchRevisions).toEqual([7]);
    expect(result.current.values).toEqual({ theme: "b2" });
  });

  it("a delayed A write and the one queued behind it complete on A without changing B", async () => {
    const aPatch = deferred<SettingsSnapshot>();
    let aPatchCalls = 0;
    const a: SettingsBackend = {
      load: () => Promise.resolve({ values: { theme: "a" }, revision: 1 }),
      patch: () => {
        aPatchCalls += 1;
        return aPatch.promise;
      },
    };
    const b = immediateBackend({ theme: "b" }, 3);
    const { result, rerender } = renderHook(({ bk }: { bk: SettingsBackend }) => useSettings(bk), { initialProps: { bk: a } });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "a" }));
    let first!: Promise<void>;
    let second!: Promise<void>;
    act(() => {
      first = result.current.set("theme", "a1");
      second = result.current.set("theme", "a2");
    });
    await act(async () => {}); // the first write starts; the second stays queued behind it
    expect(aPatchCalls).toBe(1);
    rerender({ bk: b.backend });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "b" }));
    await act(async () => {
      aPatch.resolve({ values: { theme: "a1" }, revision: 2 });
      await first;
      await second;
    });
    expect(aPatchCalls).toBe(2);
    expect(result.current.values).toEqual({ theme: "b" });
    expect(result.current.saving).toBe(false);
    expect(result.current.error).toBeNull();
  });

  it("a conflict after a switch is retried on A, and its failure neither rolls back B nor shows there", async () => {
    const aPatch = deferred<SettingsSnapshot>();
    let aPatchCalls = 0;
    const a: SettingsBackend = {
      load: () => Promise.resolve({ values: { theme: "a" }, revision: 1 }),
      patch: () => {
        aPatchCalls += 1;
        return aPatch.promise;
      },
    };
    const b = immediateBackend({ theme: "b" }, 5);
    const { result, rerender } = renderHook(({ bk }: { bk: SettingsBackend }) => useSettings(bk), { initialProps: { bk: a } });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "a" }));
    let write!: Promise<void>;
    act(() => {
      write = result.current.set("theme", "a1");
    });
    await act(async () => {}); // the write starts against A before the switch
    expect(aPatchCalls).toBe(1);
    rerender({ bk: b.backend });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "b" }));
    await act(async () => {
      aPatch.reject(Object.assign(new Error("stale"), { code: "revision_conflict" }));
      await write;
    });
    expect(aPatchCalls).toBe(2);
    expect(result.current.values).toEqual({ theme: "b" });
    expect(result.current.error).toBeNull();
  });

  it("a late failure on A leaves B's own error and its dismissed load error as they are", async () => {
    const aPatch = deferred<SettingsSnapshot>();
    const a: SettingsBackend = {
      load: () => Promise.resolve({ values: { theme: "a" }, revision: 1 }),
      patch: () => aPatch.promise,
    };
    const b: SettingsBackend = {
      load: () => Promise.reject(new Error("b cannot be read")),
      patch: () => Promise.reject(new Error("b is full")),
    };
    const { result, rerender } = renderHook(({ bk }: { bk: SettingsBackend }) => useSettings(bk), { initialProps: { bk: a } });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "a" }));
    const onA = result.current;
    let late!: Promise<void>;
    act(() => {
      late = onA.set("theme", "a1");
    });
    rerender({ bk: b });
    await waitFor(() => expect(result.current.error).toBe("b cannot be read"));
    await act(() => result.current.set("theme", "b1"));
    expect(result.current.error).toBe("b is full");

    await act(async () => {
      aPatch.reject(new Error("a is gone"));
      await late;
    });
    expect(result.current.error).toBe("b is full");
    // A handler that still holds A's write: its start does not clear B's error either.
    await act(() => onA.set("theme", "a2"));
    expect(result.current.error).toBe("b is full");
  });

  it("a child that dismisses B's load error as soon as B is shown is heard", async () => {
    const a = immediateBackend({ theme: "a" }, 1).backend;
    let loads = 0;
    const b: SettingsBackend = {
      // Known to fail before the switch; the read after it stays open.
      load: () => (loads++ === 0 ? Promise.reject(new Error("b cannot be read")) : new Promise(() => {})),
      patch: () => Promise.reject(new Error("unused")),
    };
    const other = renderHook(() => useSettings(b));
    await waitFor(() => expect(other.result.current.error).toBe("b cannot be read"));

    const seen: (string | null)[] = [];
    function Child({ clearError }: { clearError: () => void }) {
      useEffect(() => clearError(), [clearError]);
      return null;
    }
    function Page({ backend }: { backend: SettingsBackend }) {
      const settings = useSettings(backend);
      seen.push(settings.error);
      return <Child clearError={settings.clearError} />;
    }
    const page = render(<Page backend={a} />);
    await act(async () => {});
    page.rerender(<Page backend={b} />);
    await act(async () => {});
    expect(seen).toContain("b cannot be read");
    expect(seen.at(-1)).toBeNull();
  });

  it("a write that fails after the switch back to its backend shows its error", async () => {
    const aPatch = deferred<SettingsSnapshot>();
    const a: SettingsBackend = {
      load: () => Promise.resolve({ values: { theme: "a" }, revision: 1 }),
      patch: () => aPatch.promise,
    };
    const b = immediateBackend({ theme: "b" }, 3);
    const { result, rerender } = renderHook(({ bk }: { bk: SettingsBackend }) => useSettings(bk), { initialProps: { bk: a } });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "a" }));
    let late!: Promise<void>;
    act(() => {
      late = result.current.set("theme", "a1");
    });
    rerender({ bk: b.backend });
    await waitFor(() => expect(result.current.values).toEqual({ theme: "b" }));
    await act(() => result.current.set("theme", "b1"));
    rerender({ bk: a });
    await act(async () => {
      aPatch.reject(new Error("a is full"));
      await late;
    });
    expect(result.current.error).toBe("a is full");
  });
});

/** A backend whose every load() is a deferred the test settles by hand, and whose subscription handlers are exposed. */
function manualBackend() {
  const loads: ReturnType<typeof deferred<SettingsSnapshot>>[] = [];
  const handlers: (() => void)[] = [];
  let unsubscribed = 0;
  const backend: SettingsBackend = {
    load: () => {
      const d = deferred<SettingsSnapshot>();
      loads.push(d);
      return d.promise;
    },
    patch: () => Promise.reject(new Error("unused")),
    subscribe: (handler) => {
      handlers.push(() => handler([]));
      return Promise.resolve(() => {
        unsubscribed += 1;
      });
    },
  };
  return { backend, loads, handlers, unsubscribed: () => unsubscribed };
}

describe("useSettings load races (per-run cancellation and load order)", () => {
  it("when an older load resolves after a newer one, the newer values stay", async () => {
    const m = manualBackend();
    const { result } = renderHook(() => useSettings(m.backend));
    await act(async () => {});
    act(() => m.handlers[0]!()); // another window changed a key: a second load starts while the first is open
    expect(m.loads).toHaveLength(2);
    await act(async () => {
      m.loads[1]!.resolve({ values: { theme: "new" }, revision: 2 });
    });
    expect(result.current.values).toEqual({ theme: "new" });
    expect(result.current.loaded).toBe(true);
    await act(async () => {
      m.loads[0]!.resolve({ values: { theme: "old" }, revision: 1 });
    });
    expect(result.current.values).toEqual({ theme: "new" });
    expect(result.current.error).toBeNull();
  });

  it("an older load that rejects after a newer one succeeded shows no error and keeps the newer value", async () => {
    const m = manualBackend();
    const { result } = renderHook(() => useSettings(m.backend));
    await act(async () => {});
    act(() => m.handlers[0]!());
    await act(async () => {
      m.loads[1]!.resolve({ values: { theme: "new" }, revision: 2 });
    });
    await act(async () => {
      m.loads[0]!.reject(new Error("old load failed"));
    });
    expect(result.current.error).toBeNull();
    expect(result.current.values).toEqual({ theme: "new" });
    expect(result.current.loaded).toBe(true);
  });

  it("StrictMode replay: the second run joins the load the first one started", async () => {
    const m = manualBackend();
    const { result } = renderHook(() => useSettings(m.backend), { wrapper: StrictMode });
    await act(async () => {});
    expect(m.loads).toHaveLength(1);
    await act(async () => {
      m.loads[0]!.resolve({ values: { theme: "stored" }, revision: 1 });
    });
    expect(result.current.values).toEqual({ theme: "stored" });
    expect(result.current.loaded).toBe(true);
    expect(result.current.error).toBeNull();
  });

  it("StrictMode replay: the cancelled run's subscription is released and its handler starts no load", async () => {
    const m = manualBackend();
    renderHook(() => useSettings(m.backend), { wrapper: StrictMode });
    await act(async () => {});
    expect(m.handlers).toHaveLength(2);
    expect(m.unsubscribed()).toBe(1);
    act(() => m.handlers[0]!());
    expect(m.loads).toHaveLength(1);
    act(() => m.handlers[1]!());
    expect(m.loads).toHaveLength(2);
  });
});

describe("useSettings load against a completed write", () => {
  /** Loads and patches are deferreds the test settles by hand; patch calls record the revision they were given. */
  function manualWriteBackend() {
    const loads: ReturnType<typeof deferred<SettingsSnapshot>>[] = [];
    const patches: ReturnType<typeof deferred<SettingsSnapshot>>[] = [];
    const patchRevisions: (number | undefined)[] = [];
    const backend: SettingsBackend = {
      load: () => {
        const d = deferred<SettingsSnapshot>();
        loads.push(d);
        return d.promise;
      },
      patch: (_p, expected) => {
        patchRevisions.push(expected);
        const d = deferred<SettingsSnapshot>();
        patches.push(d);
        return d.promise;
      },
    };
    return { backend, loads, patches, patchRevisions };
  }

  it("a load started before a write that resolves after the write completes does not restore the old value or revision", async () => {
    const m = manualWriteBackend();
    const { result } = renderHook(() => useSettings(m.backend, { initial: { values: { theme: "light" }, revision: 1 } }));
    await act(async () => {});
    expect(m.loads).toHaveLength(1); // the mount-time load is still open
    let write!: Promise<void>;
    act(() => {
      write = result.current.set("theme", "dark");
    });
    await act(async () => {});
    expect(m.patches).toHaveLength(1);
    await act(async () => {
      m.patches[0]!.resolve({ values: { theme: "dark" }, revision: 2 });
      await write;
    });
    expect(result.current.saving).toBe(false);
    expect(result.current.values).toEqual({ theme: "dark" });
    await act(async () => {
      m.loads[0]!.resolve({ values: { theme: "light" }, revision: 1 }); // answers with the state from before the write
    });
    expect(result.current.values).toEqual({ theme: "dark" });
    expect(result.current.error).toBeNull();
    // The old load did not roll the revision back: the next write is made against the patched revision.
    let next!: Promise<void>;
    act(() => {
      next = result.current.set("size", 2);
    });
    await act(async () => {});
    expect(m.patchRevisions).toEqual([1, 2]);
    await act(async () => {
      m.patches[1]!.resolve({ values: { theme: "dark", size: 2 }, revision: 3 });
      await next;
    });
    expect(result.current.values).toEqual({ theme: "dark", size: 2 });
  });

  it("a load started before a write that rejects after the write completes shows no error and keeps the written value", async () => {
    const m = manualWriteBackend();
    const { result } = renderHook(() => useSettings(m.backend));
    await act(async () => {});
    expect(result.current.loaded).toBe(false);
    let write!: Promise<void>;
    act(() => {
      write = result.current.set("theme", "dark");
    });
    await act(async () => {});
    await act(async () => {
      m.patches[0]!.resolve({ values: { theme: "dark" }, revision: 2 });
      await write;
    });
    await act(async () => {
      m.loads[0]!.reject(new Error("old load failed"));
    });
    expect(result.current.error).toBeNull();
    expect(result.current.values).toEqual({ theme: "dark" });
    expect(result.current.loaded).toBe(true);
    expect(result.current.saving).toBe(false);
  });
});
